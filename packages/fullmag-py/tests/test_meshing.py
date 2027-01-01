from __future__ import annotations

import contextlib
import io
import json
import os
import tempfile
import threading
import unittest
import warnings
from pathlib import Path
from unittest.mock import Mock, patch
import struct
from types import SimpleNamespace

import numpy as np

import fullmag as fm
import fullmag.meshing.asset_pipeline as mesh_asset_pipeline
import fullmag.model.problem as problem_model
from fullmag.meshing import _gmsh_swept as gmsh_swept
from meshing_production_fixtures import (
    assert_monotone_p95_growth,
    characteristic_tet_size,
    distance_to_box,
)

_has_trimesh = False
try:
    import trimesh as _trimesh  # noqa: F401
    _has_trimesh = True
except ImportError:
    pass
from fullmag import _core as fullmag_core
from fullmag.meshing.asset_pipeline import (
    SharedDomainBuildReport,
    _build_shared_domain_build_report,
    _build_field_stack,
    _build_interface_fields,
    _build_object_bulk_fields,
    _build_transition_fields,
    _drop_degenerate_tetrahedra,
    _element_metric_summary_for_mask,
    _mesh_options_from_runtime_metadata,
    _node_indices_for_element_mask,
    _resolve_per_object_mesh_options,
    _resolve_effective_shared_domain_targets,
    _sanitize_surface_mesh_for_stl_export,
    _shared_domain_size_field_default_hmax,
    _shared_domain_local_size_fields,
    _study_universe_airbox_options,
    realize_fdm_grid_asset,
    realize_fem_domain_mesh_asset,
    realize_fem_domain_mesh_asset_from_components,
    realize_fem_domain_mesh_asset_from_components_with_report,
    realize_fem_mesh_asset,
)
from fullmag.meshing._mesh_targets import (
    MeshOperationStatus,
    ResolvedAirboxTarget,
    ResolvedSharedDomainTargets,
    ResolvedSharedObjectTarget,
    ThinFilmDiagnostic,
    resolve_object_preview_target,
    resolve_shared_domain_targets,
)
from fullmag.meshing._size_field_plan import _build_scoped_lower_bound_fields
from fullmag.meshing._gmsh_swept import (
    _SCOPED_LAYER_PLANE_PROOF_KEY,
    _SCOPED_LAYER_PLANE_PROOF_TOKEN,
    _fresh_scoped_layer_plane_attempt_options,
    _scaled_airbox_maximum_element_size,
    generate_swept_tetrahedral_box_airbox_mesh,
)
from fullmag.model.problem import BackendTarget, build_geometry_assets_for_request
from fullmag.model.geometry import Geometry
from fullmag.meshing._gmsh_types import (
    FEM_TOPOLOGY_VOLUME_EPS,
    MixedPeriodicTopologyError,
    _certificate_scaled_jacobian_for_scope,
    _infer_axis_aligned_periodic_pairs,
    _mixed_cell_scaled_jacobians,
)
from fullmag.meshing._gmsh_infra import _GmshProgressLogger, _gmsh_heartbeat_interval
from fullmag.meshing._gmsh_extraction import (
    _derive_facet_roles,
    _extract_gmsh_typed_connectivity,
    _orient_periodic_boundary_faces,
)
from fullmag.model.discretization import (
    MeshOperation,
    PerObjectMeshRecipe,
    SharedMeshAssemblyPolicy,
)
from fullmag.meshing.gmsh_bridge import (
    ALGO_3D_DELAUNAY,
    ALGO_3D_FRONTAL,
    ALGO_3D_HXT,
    ALGO_3D_MMG3D,
    AirboxOptions,
    MESH_SIZE_PRESETS,
    MeshData,
    MeshOptions,
    MeshQualityReport,
    SharedDomainMeshResult,
    SizeFieldData,
    _configure_gmsh_threads,
    _apply_mesh_options,
    _create_occ_geometry,
    _extract_gmsh_connectivity,
    _format_gmsh_heartbeat,
    _normalize_gmsh_log_line,
    _resolve_gmsh_thread_count,
    generate_cylinder_mesh,
    generate_mesh,
    resolve_mesh_size_controls,
)
from fullmag.meshing._gmsh_generators import (
    _add_airbox_volume_clamp_fields,
    _build_stl_volume_model,
    _build_stl_volume_model_for_component,
    _sanitize_csg_mesh_options_for_geometries,
    _mesh_stl_surface,
)
from fullmag.meshing._gmsh_extraction import _extract_periodic_pairs
from fullmag.meshing._gmsh_airbox import (
    _component_interface_size_targets as _geo_component_interface_size_targets,
)
from fullmag.meshing._gmsh_occ import (
    _add_periodic_boundary_physical_groups,
    _component_interface_size_targets as _occ_component_interface_size_targets,
    _configure_axis_periodic_surfaces,
    _periodic_candidate_surface_tags,
)
from fullmag.meshing._airbox_grading import (
    _add_airbox_grading_field,
    _airbox_boundary_distance_from_bbox,
)
from fullmag.meshing._gmsh_occ import _airbox_interface_dist_max, is_occ_compatible
from fullmag.meshing._gmsh_waveguides import add_arch_waveguide_to_occ
from fullmag.meshing.remesh_cli import (
    _geometry_from_ir,
    _mesh_options_from_dict,
    _mesh_result_payload,
    _size_field_from_dict,
    _write_quality_data_artifact_v2_if_available,
)
from fullmag.meshing.remesh_cli import _describe_remesh_job
from fullmag.meshing._gmsh_extraction import (
    _align_quality_report_to_element_tags,
    certify_extracted_periodic_mesh,
    _extract_quality_metrics,
    GmshQualityExtractionError,
    _read_mesh_file,
    UnsupportedGmshElementError,
    _meshio_cell_markers,
    build_per_domain_quality_from_mesh_arrays,
)
from fullmag.meshing._gmsh_fields import (
    _add_axis_aligned_box_distance_threshold_field,
    _add_curvature_surface_field,
    _add_narrow_region_field,
    _add_entity_distance_threshold_field,
    _match_surfaces_within_bounds,
    resolve_effective_algorithm_3d,
    validate_size_field_config,
)
from fullmag.meshing._gmsh_selectors import (
    collect_orphan_entity_diagnostics,
    resolve_entity_selectors,
)
from fullmag.meshing import remesh_cli as remesh_cli_module
from fullmag.meshing._gmsh_swept import (
    _compute_swept_quality,
    _configure_disconnected_mixed_v2_mesh_size_fields,
    classify_sweepability,
)
from fullmag.meshing.quality import validate_mesh
from fullmag.meshing.surface_assets import (
    _geometry_to_trimesh,
    _import_trimesh,
    build_surface_preview_payload,
    export_geometry_to_stl,
)
from fullmag.meshing._size_field_plan import _build_perimeter_refinement_fields
from fullmag.meshing.voxelization import VoxelMaskData, voxelize_geometry


class _RecordingFieldApi:
    def __init__(self) -> None:
        self.next_id = 1
        self.kinds: dict[int, str] = {}
        self.numbers: dict[tuple[int, str], list[float] | float] = {}
        self.strings: dict[tuple[int, str], str] = {}
        self.background: int | None = None

    def add(self, kind: str) -> int:
        field_id = self.next_id
        self.next_id += 1
        self.kinds[field_id] = kind
        return field_id

    def setNumber(self, field_id: int, name: str, value: float) -> None:
        self.numbers[(field_id, name)] = float(value)

    def setNumbers(self, field_id: int, name: str, values: list[int] | list[float]) -> None:
        self.numbers[(field_id, name)] = [float(value) for value in values]

    def setString(self, field_id: int, name: str, value: str) -> None:
        self.strings[(field_id, name)] = value

    def setAsBackgroundMesh(self, field_id: int) -> None:
        self.background = field_id


class _RecordingGmsh:
    def __init__(self) -> None:
        self.field = _RecordingFieldApi()
        self.option_values: dict[str, float] = {}
        self.model = SimpleNamespace(mesh=SimpleNamespace(field=self.field))
        self.option = SimpleNamespace(
            setNumber=lambda name, value: self.option_values.__setitem__(name, float(value))
        )


def _tet_edge_lengths_by_cylinder_scope(
    mesh: object,
    owner_marker: int,
    *,
    radius: float,
    half_height: float,
    classify_edges_by_midpoint: bool = False,
) -> tuple[list[float], list[float]]:
    nodes = np.asarray(mesh.nodes, dtype=np.float64)
    elements = np.asarray(mesh.elements, dtype=np.int32)
    element_markers = np.asarray(mesh.element_markers, dtype=np.int32)
    region_lengths: list[float] = []
    bulk_lengths: list[float] = []
    edges = ((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3))

    for index, tet in enumerate(elements):
        if element_markers[index] != owner_marker:
            continue
        edge_node_pairs = np.asarray(
            [[tet[first], tet[second]] for first, second in edges],
            dtype=np.int32,
        )
        edge_points = nodes[edge_node_pairs]
        tet_edge_lengths = np.linalg.norm(
            edge_points[:, 0, :] - edge_points[:, 1, :],
            axis=1,
        )
        if classify_edges_by_midpoint:
            # Exact through-thickness layers can place every tet centroid
            # outside a thinner authored region even when in-region edges
            # exist. Sample each edge at its own location instead.
            midpoints = edge_points.mean(axis=1)
            in_region = (
                np.hypot(midpoints[:, 0], midpoints[:, 1]) <= radius
            ) & (np.abs(midpoints[:, 2]) <= half_height)
            region_lengths.extend(tet_edge_lengths[in_region].tolist())
            bulk_lengths.extend(tet_edge_lengths[~in_region].tolist())
            continue
        centroid = nodes[tet].mean(axis=0)
        in_region = (
            np.hypot(centroid[0], centroid[1]) <= radius
            and abs(centroid[2]) <= half_height
        )
        selected_lengths = region_lengths if in_region else bulk_lengths
        selected_lengths.extend(float(length) for length in tet_edge_lengths)
    return region_lengths, bulk_lengths


def _tet_edge_midpoint_coverage_summary(
    mesh: object,
    owner_marker: int,
    *,
    radius: float,
    half_height: float,
) -> dict[str, object]:
    nodes = np.asarray(mesh.nodes, dtype=np.float64)
    elements = np.asarray(mesh.elements, dtype=np.int32)
    element_markers = np.asarray(mesh.element_markers, dtype=np.int32)
    owner_element_indices = np.flatnonzero(element_markers == owner_marker)
    owner_elements = elements[owner_element_indices]
    edge_slots = np.asarray(
        [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
        dtype=np.int32,
    )
    edge_node_indices = owner_elements[:, edge_slots]
    edge_points = nodes[edge_node_indices]
    edge_midpoints = edge_points.mean(axis=2)
    edge_lengths = np.linalg.norm(
        edge_points[:, :, 0, :] - edge_points[:, :, 1, :],
        axis=2,
    )
    radial_distance = np.hypot(edge_midpoints[:, :, 0], edge_midpoints[:, :, 1])
    axial_distance = np.abs(edge_midpoints[:, :, 2])
    within_radius = radial_distance <= radius
    within_half_height = axial_distance <= half_height
    within_cylinder = within_radius & within_half_height
    radial_excess = np.maximum(radial_distance - radius, 0.0)
    axial_excess = np.maximum(axial_distance - half_height, 0.0)
    distance_to_region = np.hypot(radial_excess, axial_excess)
    nearest_region_edge = None
    if distance_to_region.size:
        local_cell_index, edge_index = np.unravel_index(
            int(np.argmin(distance_to_region)),
            distance_to_region.shape,
        )
        nearest_region_edge = {
            "element_index": int(owner_element_indices[local_cell_index]),
            "edge_index": int(edge_index),
            "distance_to_region_m": float(
                distance_to_region[local_cell_index, edge_index]
            ),
            "radial_midpoint_distance_m": float(
                radial_distance[local_cell_index, edge_index]
            ),
            "absolute_midpoint_z_m": float(
                axial_distance[local_cell_index, edge_index]
            ),
            "edge_length_m": float(edge_lengths[local_cell_index, edge_index]),
        }
    return {
        "owner_element_count": int(len(owner_elements)),
        "owner_edge_midpoint_count": int(edge_midpoints.shape[0] * edge_midpoints.shape[1]),
        "edge_midpoints_within_radius_count": int(within_radius.sum()),
        "edge_midpoints_within_half_height_count": int(within_half_height.sum()),
        "edge_midpoints_within_finite_cylinder_count": int(within_cylinder.sum()),
        "nearest_edge_midpoint_to_finite_cylinder": nearest_region_edge,
    }


def _verified_ring_prism_chordal_volume_bound(
    nodes: np.ndarray,
    wall_faces: np.ndarray,
    *,
    radius_m: float,
    z_planes_m: list[float],
    coordinate_tolerance_m: float,
) -> tuple[float, float, float]:
    """Return polygon defect, its proven upper bound, and the maximum angle gap."""
    points = np.asarray(nodes, dtype=np.float64)
    faces = np.asarray(wall_faces, dtype=np.int64)
    planes = np.asarray(z_planes_m, dtype=np.float64)
    tolerance = float(coordinate_tolerance_m)
    radius = float(radius_m)
    if (
        points.ndim != 2
        or points.shape[1] != 3
        or faces.ndim != 2
        or faces.shape[1] != 3
        or not len(faces)
        or planes.ndim != 1
        or len(planes) < 2
        or not np.all(np.isfinite(points))
        or not np.all(np.isfinite(planes))
        or not np.isfinite(radius)
        or radius <= 0.0
        or not np.isfinite(tolerance)
        or tolerance <= 0.0
        or np.any(faces < 0)
        or np.any(faces >= len(points))
        or np.any(np.diff(planes) <= 0.0)
    ):
        raise AssertionError("ring prism chord bound requires finite complete geometry")

    wall_nodes = np.unique(faces.reshape(-1))
    wall_points = points[wall_nodes]
    radial = np.hypot(wall_points[:, 0], wall_points[:, 1])
    if np.any(np.abs(radial - radius) > tolerance):
        raise AssertionError("ring wall vertices do not lie on the authored radius")
    node_planes = np.argmin(
        np.abs(wall_points[:, 2, None] - planes[None, :]), axis=1
    )
    if np.any(np.abs(wall_points[:, 2] - planes[node_planes]) > tolerance):
        raise AssertionError("ring wall has vertices between exact layer planes")

    plane_xy: list[np.ndarray] = []
    for plane_index in range(len(planes)):
        selected = np.flatnonzero(node_planes == plane_index)
        xy = wall_points[selected, :2]
        if len(xy) < 3:
            raise AssertionError("ring wall has an incomplete plane vertex set")
        angles = np.mod(np.arctan2(xy[:, 1], xy[:, 0]), 2.0 * np.pi)
        ordered_xy = xy[np.argsort(angles, kind="stable")]
        if np.any(np.linalg.norm(np.diff(ordered_xy, axis=0), axis=1) <= tolerance):
            raise AssertionError("ring plane contains duplicate polygon vertices")
        plane_xy.append(ordered_xy)

    reference_xy = plane_xy[0]
    reference_angles = np.mod(
        np.arctan2(reference_xy[:, 1], reference_xy[:, 0]), 2.0 * np.pi
    )
    vertex_count = len(reference_xy)
    for xy in plane_xy[1:]:
        if len(xy) != vertex_count:
            raise AssertionError("ring layer planes have different polygon vertex counts")
        matched = []
        for point in xy:
            distances = np.linalg.norm(reference_xy - point, axis=1)
            match = int(np.argmin(distances))
            if float(distances[match]) > tolerance:
                raise AssertionError("ring layer planes do not share the same XY polygon")
            matched.append(match)
        if len(set(matched)) != vertex_count:
            raise AssertionError("ring layer plane mapping is not one-to-one")

    order = np.argsort(reference_angles, kind="stable")
    ordered_angles = reference_angles[order]
    gaps = np.diff(
        np.concatenate((ordered_angles, [ordered_angles[0] + 2.0 * np.pi]))
    )
    if np.any(gaps <= 0.0) or float(np.max(gaps)) > np.pi + tolerance / radius:
        raise AssertionError("ring polygon must be convex with angular gaps no larger than pi")

    def reference_vertex(xy: np.ndarray) -> int:
        distances = np.linalg.norm(reference_xy - xy, axis=1)
        index = int(np.argmin(distances))
        if float(distances[index]) > tolerance:
            raise AssertionError("ring side facet has a vertex outside the common polygon")
        return index

    faces_by_side: dict[tuple[int, int], list[tuple[tuple[int, int], ...]]] = {}
    for face in faces:
        if len(set(int(node) for node in face)) != 3:
            raise AssertionError("ring side facet must have three distinct nodes")
        face_points = points[face]
        plane_ids = np.argmin(
            np.abs(face_points[:, 2, None] - planes[None, :]), axis=1
        )
        if np.any(np.abs(face_points[:, 2] - planes[plane_ids]) > tolerance):
            raise AssertionError("ring side facet contains an off-plane wall vertex")
        slab_ids = np.unique(plane_ids)
        if len(slab_ids) != 2 or int(slab_ids[1]) != int(slab_ids[0]) + 1:
            raise AssertionError("ring side facet does not span one adjacent layer slab")
        face_corners = tuple(
            (int(plane_id), reference_vertex(point))
            for plane_id, point in zip(plane_ids, face_points[:, :2], strict=True)
        )
        if len(set(face_corners)) != 3:
            raise AssertionError("ring side facet repeats a prism corner")
        vertices = sorted({vertex for _, vertex in face_corners})
        if len(vertices) != 2:
            raise AssertionError("ring side facet is not on one vertical polygon side")
        first, second = vertices
        if (first + 1) % vertex_count == second:
            edge = first
        elif (second + 1) % vertex_count == first:
            edge = second
        else:
            raise AssertionError("ring side facet skips a polygon edge")
        key = (int(slab_ids[0]), edge)
        faces_by_side.setdefault(key, []).append(tuple(sorted(face_corners)))

    expected_faces = {
        (slab, edge)
        for slab in range(len(planes) - 1)
        for edge in range(vertex_count)
    }
    if set(faces_by_side) != expected_faces:
        raise AssertionError("ring wall is missing a polygon side in one layer slab")
    for (slab, edge), triangles in faces_by_side.items():
        if len(triangles) != 2:
            raise AssertionError("each prism side must have exactly two triangles")
        if len(set(triangles)) != 2:
            raise AssertionError("ring prism side contains a duplicate triangle")
        next_vertex = (edge + 1) % vertex_count
        expected_corners = {
            (slab, edge),
            (slab, next_vertex),
            (slab + 1, edge),
            (slab + 1, next_vertex),
        }
        first_triangle, second_triangle = (set(triangle) for triangle in triangles)
        shared_diagonal = first_triangle & second_triangle
        valid_diagonals = {
            frozenset(((slab, edge), (slab + 1, next_vertex))),
            frozenset(((slab, next_vertex), (slab + 1, edge))),
        }
        if (
            first_triangle | second_triangle != expected_corners
            or len(shared_diagonal) != 2
            or frozenset(shared_diagonal) not in valid_diagonals
        ):
            raise AssertionError(
                "ring prism side triangles must be complementary halves of one quad"
            )

    area_deficit = 0.5 * radius**2 * float(np.sum(gaps - np.sin(gaps)))
    thickness = float(planes[-1] - planes[0])
    defect = thickness * area_deficit
    bound = np.pi * thickness * radius**2 * float(np.max(gaps)) ** 2 / 6.0
    return defect, bound, float(np.max(gaps))

def _rectangle_patch_boundary_edges(
    nodes: np.ndarray,
    faces: np.ndarray,
    *,
    axes: tuple[int, int],
    bounds: tuple[float, float, float, float],
    coordinate_tolerance_m: float,
) -> set[tuple[int, int]]:
    """Return the expected segmented perimeter edges of a planar rectangle patch."""
    points = np.asarray(nodes, dtype=np.float64)
    triangles = np.asarray(faces, dtype=np.int64)
    tolerance = float(coordinate_tolerance_m)
    node_ids = np.unique(triangles.reshape(-1))
    expected: set[tuple[int, int]] = set()
    for side_index, tangent_index in ((0, 1), (1, 0)):
        side_axis = axes[side_index]
        tangent_axis = axes[tangent_index]
        side_min, side_max = bounds[2 * side_index : 2 * side_index + 2]
        tangent_min, tangent_max = bounds[2 * tangent_index : 2 * tangent_index + 2]
        for side_value in (side_min, side_max):
            side_nodes = node_ids[
                np.abs(points[node_ids, side_axis] - side_value) <= tolerance
            ]
            if len(side_nodes) < 2:
                raise AssertionError("planar patch is missing a rectangle boundary side")
            order = np.argsort(points[side_nodes, tangent_axis], kind="stable")
            ordered_nodes = side_nodes[order]
            tangent_values = points[ordered_nodes, tangent_axis]
            if (
                abs(float(tangent_values[0]) - tangent_min) > tolerance
                or abs(float(tangent_values[-1]) - tangent_max) > tolerance
                or np.any(np.diff(tangent_values) <= tolerance)
            ):
                raise AssertionError("planar patch rectangle perimeter is incomplete")
            for first, second in zip(ordered_nodes[:-1], ordered_nodes[1:], strict=True):
                expected.add(tuple(sorted((int(first), int(second)))))
    return expected


def _verified_planar_patch_area(
    nodes: np.ndarray,
    faces: np.ndarray,
    *,
    fixed_axis: int,
    fixed_value: float,
    axes: tuple[int, int],
    bounds: tuple[float, float, float, float],
    expected_boundary_edges: set[tuple[int, int]],
    expected_area_m2: float,
    area_tolerance_m2: float,
    coordinate_tolerance_m: float,
) -> float:
    """Check planar triangle incidence and return its summed geometric area."""
    points = np.asarray(nodes, dtype=np.float64)
    triangles = np.asarray(faces, dtype=np.int64)
    tolerance = float(coordinate_tolerance_m)
    if triangles.ndim != 2 or triangles.shape[1] != 3 or not len(triangles):
        raise AssertionError("planar patch requires nonempty triangle facets")
    if np.any(triangles < 0) or np.any(triangles >= len(points)):
        raise AssertionError("planar patch contains an invalid node index")
    if np.any(np.abs(points[triangles, fixed_axis] - fixed_value) > tolerance):
        raise AssertionError("planar patch contains a nonplanar triangle")

    u_min, u_max, v_min, v_max = bounds
    projected = points[triangles][:, :, axes]
    if (
        np.any(projected[:, :, 0] < u_min - tolerance)
        or np.any(projected[:, :, 0] > u_max + tolerance)
        or np.any(projected[:, :, 1] < v_min - tolerance)
        or np.any(projected[:, :, 1] > v_max + tolerance)
    ):
        raise AssertionError("planar patch triangle lies outside its CAD rectangle")

    edge_incidence: dict[tuple[int, int], int] = {}
    face_signatures: set[tuple[int, int, int]] = set()
    areas: list[float] = []
    for face, triangle in zip(triangles, projected, strict=True):
        node_ids = tuple(sorted(int(node) for node in face))
        if len(set(node_ids)) != 3 or node_ids in face_signatures:
            raise AssertionError("planar patch contains a duplicate or degenerate triangle")
        face_signatures.add(node_ids)
        first = triangle[1] - triangle[0]
        second = triangle[2] - triangle[0]
        area = 0.5 * abs(float(first[0] * second[1] - first[1] * second[0]))
        if not np.isfinite(area) or area <= 0.0:
            raise AssertionError("planar patch contains a zero-area triangle")
        areas.append(area)
        for first_node, second_node in (
            (face[0], face[1]),
            (face[1], face[2]),
            (face[2], face[0]),
        ):
            edge = tuple(sorted((int(first_node), int(second_node))))
            edge_incidence[edge] = edge_incidence.get(edge, 0) + 1
            if edge_incidence[edge] > 2:
                raise AssertionError("planar patch edge has nonmanifold incidence")

    actual_boundary_edges = {
        edge for edge, incidence in edge_incidence.items() if incidence == 1
    }
    if actual_boundary_edges != expected_boundary_edges or any(
        incidence not in {1, 2} for incidence in edge_incidence.values()
    ):
        raise AssertionError("planar patch has incomplete boundary or edge incidence")
    area_sum = float(np.sum(areas))
    if abs(area_sum - float(expected_area_m2)) > float(area_tolerance_m2):
        raise AssertionError("planar patch area does not cover its CAD region")
    return area_sum

def _classify_ring_body_boundary_face(
    face_points: np.ndarray,
    *,
    radius_m: float,
    z_bounds_m: tuple[float, float],
    xy_bounds_m: tuple[float, float],
    coordinate_tolerance_m: float,
) -> str:
    """Require each body-boundary triangle to have one geometric owner."""
    points = np.asarray(face_points, dtype=np.float64)
    tolerance = float(coordinate_tolerance_m)
    radius = float(radius_m)
    z_min, z_max = z_bounds_m
    xy_min, xy_max = xy_bounds_m
    if (
        points.shape != (3, 3)
        or not np.all(np.isfinite(points))
        or not np.isfinite(tolerance)
        or tolerance <= 0.0
        or not np.isfinite(radius)
        or radius <= 0.0
    ):
        raise AssertionError("body boundary classification requires finite triangle geometry")

    matches: list[str] = []
    if np.all(np.abs(points[:, 2] - z_min) <= tolerance):
        matches.append("cap_lower")
    if np.all(np.abs(points[:, 2] - z_max) <= tolerance):
        matches.append("cap_upper")
    for axis, label in ((0, "x"), (1, "y")):
        if np.all(np.abs(points[:, axis] - xy_min) <= tolerance):
            matches.append(f"outer_{label}_min")
        if np.all(np.abs(points[:, axis] - xy_max) <= tolerance):
            matches.append(f"outer_{label}_max")

    radial = np.hypot(points[:, 0], points[:, 1])
    if (
        np.all(np.abs(radial - radius) <= tolerance)
        and float(np.ptp(points[:, 2])) > tolerance
        and float(np.min(points[:, 2])) >= z_min - tolerance
        and float(np.max(points[:, 2])) <= z_max + tolerance
    ):
        matches.append("hole_wall")

    if len(matches) != 1:
        raise AssertionError(
            "body boundary facet must match exactly one cap, outer side, or hole wall"
        )
    return matches[0]


def _verify_closed_triangle_surface(faces: np.ndarray) -> None:
    """Require a nonduplicated triangular shell with two faces at every edge."""
    triangles = np.asarray(faces, dtype=np.int64)
    if triangles.ndim != 2 or triangles.shape[1] != 3 or not len(triangles):
        raise AssertionError("closed surface requires nonempty triangle facets")
    edge_incidence: dict[tuple[int, int], int] = {}
    face_signatures: set[tuple[int, int, int]] = set()
    for face in triangles:
        signature = tuple(sorted(int(node) for node in face))
        if len(set(signature)) != 3 or signature in face_signatures:
            raise AssertionError("closed surface contains a duplicate or degenerate triangle")
        face_signatures.add(signature)
        for first, second in (
            (face[0], face[1]),
            (face[1], face[2]),
            (face[2], face[0]),
        ):
            edge = tuple(sorted((int(first), int(second))))
            edge_incidence[edge] = edge_incidence.get(edge, 0) + 1
    if any(incidence != 2 for incidence in edge_incidence.values()):
        raise AssertionError("closed body boundary edge must have exactly two incident facets")


def _polygonal_ring_annular_cap_area(
    *,
    radius_m: float,
    angular_gaps_rad: np.ndarray,
    outer_width_m: float,
    outer_height_m: float,
) -> float:
    """Return rectangle area minus the inscribed polygon's hole area."""
    radius = float(radius_m)
    gaps = np.asarray(angular_gaps_rad, dtype=np.float64)
    width = float(outer_width_m)
    height = float(outer_height_m)
    if (
        not np.isfinite(radius)
        or radius <= 0.0
        or gaps.ndim != 1
        or not len(gaps)
        or not np.all(np.isfinite(gaps))
        or np.any(gaps <= 0.0)
        or not np.isfinite(width)
        or width <= 0.0
        or not np.isfinite(height)
        or height <= 0.0
    ):
        raise AssertionError("annular cap area requires finite positive ring geometry")
    polygon_hole_area = 0.5 * radius**2 * float(np.sum(np.sin(gaps)))
    annular_area = width * height - polygon_hole_area
    if not np.isfinite(annular_area) or annular_area <= 0.0:
        raise AssertionError("annular cap area must remain positive and finite")
    return annular_area


def _write_density_failure_capture(
    artifact_dir: Path,
    *,
    test_id: str,
    nodes: np.ndarray,
    elements: np.ndarray,
    element_markers: np.ndarray,
    magnetic_marker: int,
    cylinder_radius: float,
    cylinder_half_height: float,
    region_edge_lengths: list[float],
    bulk_edge_lengths: list[float],
    evidence_context: dict[str, object],
    sample_membership: str = "tetrahedron_centroid",
) -> None:
    import hashlib

    artifact_dir.mkdir(parents=True, exist_ok=True)
    centroids = nodes[elements].mean(axis=1)
    magnetic_mask = np.asarray(element_markers) == magnetic_marker
    cylinder_mask = (
        (np.hypot(centroids[:, 0], centroids[:, 1]) <= cylinder_radius)
        & (np.abs(centroids[:, 2]) <= cylinder_half_height)
    )
    edge_slots = np.asarray([[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]])
    edge_nodes = elements[:, edge_slots]
    edge_lengths = np.linalg.norm(
        nodes[edge_nodes[:, :, 0]] - nodes[edge_nodes[:, :, 1]],
        axis=2,
    )
    edge_midpoints = nodes[edge_nodes].mean(axis=2)
    edge_midpoint_roi_mask = (
        (np.hypot(edge_midpoints[:, :, 0], edge_midpoints[:, :, 1]) <= cylinder_radius)
        & (np.abs(edge_midpoints[:, :, 2]) <= cylinder_half_height)
    )
    edge_midpoint_coverage = _tet_edge_midpoint_coverage_summary(
        SimpleNamespace(
            nodes=nodes,
            elements=elements,
            element_markers=element_markers,
        ),
        magnetic_marker,
        radius=cylinder_radius,
        half_height=cylinder_half_height,
    )
    mesh_path = artifact_dir / "mesh-and-roi.npz"
    np.savez_compressed(
        mesh_path,
        nodes_m=np.asarray(nodes),
        elements=np.asarray(elements),
        element_markers=np.asarray(element_markers),
        centroids_m=centroids,
        edge_node_indices=edge_nodes,
        edge_lengths_m=edge_lengths,
        magnetic_element_mask=magnetic_mask,
        finite_cylinder_element_mask=cylinder_mask,
        selected_roi_element_indices=np.flatnonzero(magnetic_mask & cylinder_mask),
        bulk_element_indices=np.flatnonzero(magnetic_mask & ~cylinder_mask),
        edge_midpoint_roi_mask=edge_midpoint_roi_mask,
        selected_roi_edge_midpoint_indices=np.argwhere(
            magnetic_mask[:, None] & edge_midpoint_roi_mask
        ),
        region_edge_lengths_m=np.asarray(region_edge_lengths),
        bulk_edge_lengths_m=np.asarray(bulk_edge_lengths),
    )

    def statistics(lengths: list[float]) -> dict[str, object]:
        values = np.asarray(lengths, dtype=np.float64)
        if values.size == 0:
            return {
                "count": 0,
                "finite_count": 0,
                "min_m": None,
                "p05_m": None,
                "median_m": None,
                "p95_m": None,
                "max_m": None,
            }
        return {
            "count": int(values.size),
            "finite_count": int(np.isfinite(values).sum()),
            "min_m": float(values.min()),
            "p05_m": float(np.quantile(values, 0.05)),
            "median_m": float(np.median(values)),
            "p95_m": float(np.quantile(values, 0.95)),
            "max_m": float(values.max()),
        }

    evidence = dict(evidence_context)
    evidence.update(
        {
            "schema_version": "fullmag.meshing.density_failure.v1",
            "test": test_id,
            "units": {"coordinates": "m", "edge_lengths": "m"},
            "selection": {
                "magnetic_marker": magnetic_marker,
                "cylinder_radius_m": cylinder_radius,
                "cylinder_half_height_m": cylinder_half_height,
                "membership": (
                    "magnetic marker and finite-cylinder edge midpoint"
                    if sample_membership == "edge_midpoint"
                    else "magnetic marker and finite-cylinder tetrahedron centroid"
                ),
                "edge_weighting": "six edges per tetrahedron, shared edges repeated",
                "roi_element_count": int((magnetic_mask & cylinder_mask).sum()),
                "centroid_roi_element_count": int(
                    (magnetic_mask & cylinder_mask).sum()
                ),
                "roi_edge_midpoint_count": edge_midpoint_coverage[
                    "edge_midpoints_within_finite_cylinder_count"
                ],
                "bulk_element_count": int((magnetic_mask & ~cylinder_mask).sum()),
            },
            "edge_midpoint_coverage": edge_midpoint_coverage,
            "region_edge_statistics": statistics(region_edge_lengths),
            "bulk_edge_statistics": statistics(bulk_edge_lengths),
            "mesh_payload": {
                "path": mesh_path.name,
                "sha256": hashlib.sha256(mesh_path.read_bytes()).hexdigest(),
                "node_count": int(len(nodes)),
                "element_count": int(len(elements)),
            },
        }
    )
    (artifact_dir / "failure-evidence.json").write_text(
        json.dumps(evidence, indent=2, allow_nan=False) + "\n",
        encoding="utf-8",
    )


class LayeredMeshDslValidationTests(unittest.TestCase):
    def setUp(self) -> None:
        fm.reset()
        self.film = fm.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")

    def tearDown(self) -> None:
        fm.reset()

    def test_thin_film_rejects_invalid_prismatic_requests_before_lowering(self) -> None:
        invalid = (
            {"layers": 0, "topology": "prismatic"},
            {"layers": True, "topology": "prismatic"},
            {"layers": 1.5, "topology": "prismatic"},
            {"layers": 1, "topology": "unknown"},
            {"layers": 1, "topology": "prismatic", "order": 2},
            {"layers": 1, "topology": "prismatic", "transition": "unknown"},
        )
        for kwargs in invalid:
            with self.subTest(kwargs=kwargs), self.assertRaises((TypeError, ValueError)):
                self.film.mesh.thin_film(**kwargs)

        with self.assertRaises(ValueError):
            self.film.mesh.thin_film(
                layers=1,
                topology="prismatic",
                exact_layers=False,
            )
        fm.mode("hybrid")
        with self.assertRaises(ValueError):
            self.film.mesh.thin_film(
                layers=1,
                topology="prismatic",
                exact_layers=False,
            )

    def test_swept_rejects_invalid_or_contradictory_requests_before_lowering(self) -> None:
        invalid = (
            {"elements": 0},
            {"elements": True},
            {"elements": 1.5},
            {"elements": 1, "transition": "unknown"},
            {
                "elements": 1,
                "face_meshing": "quadrilateral",
                "transition": "pyramid_to_tetrahedra",
            },
        )
        for kwargs in invalid:
            with self.subTest(kwargs=kwargs), self.assertRaises((TypeError, ValueError)):
                self.film.mesh.swept(**kwargs)

    def test_layered_mesh_mutation_sequences_replace_stale_typed_intent(self) -> None:
        self.film.mesh.thin_film(layers=2, topology="prismatic")
        self.film.mesh.thin_film(layers=3)
        legacy = self.film._mesh_spec
        self.assertEqual(legacy.mesh_strategy, "thin_film_tetrahedral")
        self.assertEqual(legacy.through_thickness_elements, 3)
        self.assertIsNone(legacy.topology)
        self.assertIsNone(legacy.sweep_direction)
        self.assertIsNone(legacy.element_family)
        self.assertIsNone(legacy.transition_policy)
        self.assertIsNone(legacy.exact_layer_count)

        self.film.mesh.thin_film(layers=2, topology="prismatic")
        self.film.mesh.swept(elements=4, sweep_direction="x", transition="reject")
        swept = self.film._mesh_spec
        self.assertEqual(swept.mesh_strategy, "swept_prism")
        self.assertEqual(swept.through_thickness_elements, 4)
        self.assertIsNone(swept.topology)
        self.assertEqual(swept.sweep_direction, "x")
        self.assertEqual(swept.element_family, "prism")
        self.assertEqual(swept.transition_policy, "reject")
        self.assertIs(swept.exact_layer_count, True)

    def test_prismatic_configure_rejects_contradiction_atomically(self) -> None:
        self.film.mesh.thin_film(layers=2, topology="prismatic")
        before = self.film._mesh_spec
        with self.assertRaisesRegex(ValueError, "order=1"):
            self.film.mesh(order=2)
        after = self.film._mesh_spec
        self.assertIs(after, before)
        self.assertEqual(after.order, 1)
        self.assertEqual(after.topology, "prismatic")

        with self.assertRaisesRegex(ValueError, "layered mesh intent is incomplete"):
            fm.geometry(fm.Box(20e-9, 10e-9, 1e-9), name="incomplete").mesh(
                mesh_strategy="swept_prism"
            )

    def test_direct_layered_mesh_api_rejects_invalid_intent_atomically(self) -> None:
        self.film.mesh.thin_film(layers=2, topology="prismatic")
        before = self.film._mesh_spec

        invalid_calls = (
            lambda: self.film.mesh.configure(exact_layer_count="yes"),
            lambda: self.film.mesh(through_thickness_distribution="unknown"),
            lambda: self.film.mesh.configure(
                through_thickness_distribution="linear",
                exact_layer_count=True,
            ),
            lambda: self.film.mesh.configure(through_thickness_element_ratio=True),
            lambda: self.film.mesh.configure(through_thickness_element_ratio="1.5"),
            lambda: self.film.mesh.configure(through_thickness_element_ratio=0.0),
            lambda: self.film.mesh.configure(through_thickness_element_ratio=float("inf")),
            lambda: self.film.mesh.configure(through_thickness_element_ratio=float("nan")),
            lambda: self.film.mesh.configure(through_thickness_symmetric="yes"),
            lambda: self.film.mesh.configure(through_thickness_element_ratio=1.5),
            lambda: self.film.mesh.configure(through_thickness_symmetric=True),
        )
        for invalid_call in invalid_calls:
            with self.subTest(call=invalid_call), self.assertRaises(
                (TypeError, ValueError)
            ):
                invalid_call()
            self.assertIs(self.film._mesh_spec, before)
            self.assertEqual(before.through_thickness_distribution, "fixed")
            self.assertIs(before.exact_layer_count, True)

    def test_direct_layered_mesh_api_rejects_incomplete_typed_intent(self) -> None:
        for kwargs in (
            {"sweep_direction": "x"},
            {"element_family": "prism"},
            {"transition_policy": "reject"},
            {"exact_layer_count": True},
            {"through_thickness_element_ratio": 1.5},
            {"through_thickness_symmetric": True},
        ):
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(
                ValueError, "layered mesh intent is incomplete"
            ):
                self.film.mesh(**kwargs)

    def test_mixed_periodic_request_is_rejected_before_gmsh(self) -> None:
        options = MeshOptions(
            mesh_strategy="swept_prism",
            through_thickness_elements=2,
            through_thickness_distribution="fixed",
            sweep_face_meshing="triangular",
            periodic_pair_ids=["x_faces"],
        )
        with patch("fullmag.meshing._gmsh_generators._import_gmsh") as import_gmsh:
            with self.assertRaises(MixedPeriodicTopologyError) as raised:
                generate_mesh(self.film, hmax=20e-9, options=options)

        self.assertEqual(raised.exception.code, "mixed_periodic_topology_unsupported")
        self.assertIn("free_tetrahedral", str(raised.exception))
        import_gmsh.assert_not_called()

    def test_per_object_recipe_rejects_invalid_direct_size_targets(self) -> None:
        invalid = (
            {"maximum_element_size": -1.0},
            {"minimum_element_size": 0.0},
            {"hmax": float("nan")},
            {"hmin": float("inf")},
            {"maximum_element_size": True},
            {"maximum_element_size": "1e-9"},
            {"minimum_element_size": 2.0, "maximum_element_size": 1.0},
            {"hmin": 2.0, "hmax": 1.0},
        )
        for kwargs in invalid:
            with self.subTest(kwargs=kwargs), self.assertRaises((TypeError, ValueError)):
                PerObjectMeshRecipe(**kwargs)

    def test_per_object_recipe_rejects_invalid_direct_numeric_controls(self) -> None:
        invalid = (
            {"size_factor": 0.0},
            {"curvature_factor": float("nan")},
            {"growth_rate": -1.0},
            {"growth_rate": float("inf")},
            {"narrow_region_resolution": 0.0},
            {"boundary_layer_thickness": -1.0},
            {"boundary_layer_stretching": float("nan")},
            {"through_thickness_element_ratio": 0.0},
            {"size_from_curvature": -1},
            {"narrow_regions": -1},
            {"optimize_iters": 0},
            {"boundary_layer_count": 0},
            {"algorithm_2d": True},
            {"algorithm_3d": 1.5},
            {"algorithm_2d": float("inf")},
            {"through_thickness_symmetric": "false"},
        )
        for kwargs in invalid:
            with self.subTest(kwargs=kwargs), self.assertRaises((TypeError, ValueError)):
                PerObjectMeshRecipe(**kwargs)

        recipe = PerObjectMeshRecipe(algorithm_2d=np.int64(6), algorithm_3d=np.int64(10))
        self.assertEqual((recipe.algorithm_2d, recipe.algorithm_3d), (6, 10))
        self.assertIs(type(recipe.algorithm_2d), int)
        self.assertIs(type(recipe.algorithm_3d), int)
        recipe = PerObjectMeshRecipe(
            size_from_curvature=np.int64(6),
            narrow_regions=np.int64(10),
        )
        self.assertEqual((recipe.size_from_curvature, recipe.narrow_regions), (6, 10))
        self.assertIs(type(recipe.size_from_curvature), int)
        self.assertIs(type(recipe.narrow_regions), int)
        recipe = PerObjectMeshRecipe(
            optimize_iters=np.int64(2),
            boundary_layer_count=np.int64(3),
        )
        self.assertEqual((recipe.optimize_iters, recipe.boundary_layer_count), (2, 3))
        self.assertIs(type(recipe.optimize_iters), int)
        self.assertIs(type(recipe.boundary_layer_count), int)
        json.dumps(recipe.to_ir())
        self.assertEqual(PerObjectMeshRecipe(smoothing_steps=0).smoothing_steps, 0)

    def test_shared_mesh_assembly_policy_rejects_invalid_contract_values(self) -> None:
        invalid = (
            {"enforce_conforming": "false"},
            {"enforce_conforming": 1},
            {"airbox_hmax_factor": float("nan")},
            {"airbox_hmax_factor": float("inf")},
            {"airbox_hmax_factor": 0.0},
            {"interface_hmax_factor": float("nan")},
        )
        for kwargs in invalid:
            with self.subTest(kwargs=kwargs), self.assertRaises((TypeError, ValueError)):
                SharedMeshAssemblyPolicy(**kwargs)

    def test_non_default_shared_mesh_assembly_policy_fails_closed_before_generation(self) -> None:
        film = fm.Box(size=(200e-9, 200e-9, 10e-9), name="film")

        with patch(
            "fullmag.meshing.asset_pipeline.generate_shared_domain_mesh_from_components",
        ) as generator:
            with self.assertRaisesRegex(
                ValueError,
                "shared_mesh_assembly_policy_unsupported",
            ):
                realize_fem_domain_mesh_asset_from_components_with_report(
                    [film],
                    fm.FEM(order=1, hmax=20e-9),
                    assembly_policy=SharedMeshAssemblyPolicy(
                        interface_hmax_factor=0.25,
                    ),
                )

        generator.assert_not_called()

    def test_per_object_recipe_rejects_unavailable_object_mesh_source(self) -> None:
        with self.assertRaisesRegex(ValueError, r"FEM\(mesh=\.\.\.\)"):
            PerObjectMeshRecipe(source="object.mesh")

    def test_per_object_recipe_validates_and_normalizes_size_vocabulary(self) -> None:
        with self.assertRaisesRegex(ValueError, "calibrate_for"):
            PerObjectMeshRecipe(calibrate_for="unknown")
        with self.assertRaisesRegex(ValueError, "size_preset"):
            PerObjectMeshRecipe(size_preset="unknown")

        recipe = PerObjectMeshRecipe(
            calibrate_for="Micromagnetics Relaxation",
            size_preset="Extra Fine",
        )
        self.assertEqual(recipe.calibrate_for, "micromagnetics_relaxation")
        self.assertEqual(recipe.size_preset, "extra_fine")

        for alias, canonical in (
            ("very_fine", "extra_fine"),
            ("extrafine", "extra_fine"),
            ("coarser_mesh", "coarser"),
        ):
            with self.subTest(alias=alias):
                self.assertEqual(
                    PerObjectMeshRecipe(size_preset=alias).size_preset,
                    canonical,
                )

    def test_per_object_recipe_rejects_boolean_order_and_normalizes_integral(self) -> None:
        with self.assertRaisesRegex(TypeError, "order must be an integer"):
            PerObjectMeshRecipe(order=True)

        recipe = PerObjectMeshRecipe(order=np.int64(2))
        self.assertEqual(recipe.order, 2)
        self.assertIs(type(recipe.order), int)

    def test_per_object_recipe_rejects_invalid_or_incoherent_layered_intent(self) -> None:
        invalid = (
            {"through_thickness_elements": 0},
            {"through_thickness_elements": True},
            {"topology": "unknown"},
            {"sweep_direction": "diagonal"},
            {"element_family": "tet"},
            {"transition_policy": "unknown"},
            {
                "mesh_strategy": "swept_prism",
                "through_thickness_elements": 1,
                "through_thickness_distribution": "fixed",
                "sweep_face_meshing": "triangular",
                "topology": "tetrahedral",
                "sweep_direction": "auto",
                "element_family": "prism",
                "transition_policy": "pyramid_to_tetrahedra",
                "exact_layer_count": True,
            },
            {
                "mesh_strategy": "swept_prism",
                "through_thickness_elements": 1,
                "through_thickness_distribution": "fixed",
                "sweep_face_meshing": "triangular",
                "topology": "prismatic",
                "sweep_direction": "auto",
                "element_family": "prism",
                "transition_policy": "pyramid_to_tetrahedra",
                "exact_layer_count": False,
            },
        )
        for kwargs in invalid:
            with self.subTest(kwargs=kwargs), self.assertRaises((TypeError, ValueError)):
                PerObjectMeshRecipe(**kwargs)

        valid = PerObjectMeshRecipe(
            mesh_strategy="swept_prism",
            order=1,
            through_thickness_elements=1,
            through_thickness_distribution="fixed",
            sweep_face_meshing="triangular",
            sweep_direction="x",
            element_family="prism",
            transition_policy="reject",
            exact_layer_count=True,
        )
        self.assertEqual(valid.to_ir()["transition_policy"], "reject")


class MeshScaffoldTests(unittest.TestCase):
    def test_periodic_boundary_faces_are_oriented_outward_from_owner_tetrahedron(self) -> None:
        nodes = np.asarray(
            [
                [0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0],
            ],
            dtype=np.float64,
        )
        elements = np.asarray([[0, 1, 2, 3]], dtype=np.int32)
        boundary_faces = np.asarray([[0, 1, 2]], dtype=np.int32)
        boundary_markers = np.asarray([10], dtype=np.int32)

        _orient_periodic_boundary_faces(
            nodes,
            elements,
            boundary_faces,
            boundary_markers,
            [
                {
                    "marker_a": 10,
                    "marker_b": 11,
                }
            ],
        )

        np.testing.assert_array_equal(boundary_faces, [[0, 2, 1]])

    def test_multi_body_rotated_annular_csg_can_use_native_conformal_occ(self) -> None:
        layer = fm.Box(size=(300e-9, 1000e-9, 10e-9), name="layer")
        ring = fm.Difference(
            base=fm.Cylinder(radius=150e-9, height=50e-9, axis=(1.0, 0.0, 0.0), name="ring_outer"),
            tool=fm.Cylinder(radius=50e-9, height=50e-9, axis=(1.0, 0.0, 0.0), name="ring_inner"),
            name="ring",
        ).translate((0.0, 0.0, 165e-9))

        self.assertTrue(is_occ_compatible([layer, ring]))

    def test_airbox_interface_targets_ignore_component_bulk_hmax(self) -> None:
        options = MeshOptions(
            size_fields=[
                {
                    "kind": "ComponentVolumeConstant",
                    "params": {
                        "GeometryName": "layer",
                        "VIn": 8e-9,
                    },
                },
                {
                    "kind": "InterfaceShellThreshold",
                    "params": {
                        "GeometryName": "layer",
                        "SizeMin": 3e-9,
                    },
                },
            ]
        )

        self.assertEqual(
            _geo_component_interface_size_targets(options),
            {"layer": 3e-9},
        )
        self.assertEqual(
            _occ_component_interface_size_targets(options),
            {"layer": 3e-9},
        )

    def test_air_grading_uses_each_body_target_only_for_an_implicit_minimum(self) -> None:
        options = MeshOptions(size_fields=[
            {"kind": "ComponentVolumeConstant", "params": {"GeometryName": "left", "VIn": 4e-9}},
            {"kind": "ComponentVolumeConstant", "params": {"GeometryName": "right", "VIn": 8e-9}},
            {"kind": "InterfaceShellThreshold", "params": {"GeometryName": "tip", "SizeMin": 2e-9}},
            {"kind": "ComponentVolumeConstant", "params": {"GeometryName": "tip", "VIn": 6e-9}},
        ])
        implicit = MeshOptions(
            size_fields=options.size_fields,
            _airbox_body_sizes=(("left", 4e-9), ("right", 8e-9), ("tip", 6e-9), ("other", 12e-9)),
        )
        for targets in (_occ_component_interface_size_targets, _geo_component_interface_size_targets):
            self.assertEqual(targets(options), {"tip": 2e-9})
            self.assertEqual(
                targets(implicit),
                {"left": 4e-9, "right": 8e-9, "tip": 2e-9, "other": 12e-9},
            )

    def test_air_grading_rejects_the_previous_shared_domain_cache_key(self) -> None:
        from fullmag.meshing.persistence import _document_sha256

        body = fm.Box((64e-9, 32e-9, 16e-9), name="body")
        hints = fm.FEM(order=1, hmax=16e-9)

        air = {"size": [256e-9, 192e-9, 128e-9], "airbox_hmax": 64e-9, "airbox_growth_rate": 1.2}
        for universe, workflow, changed in (
            (air, None, True),
            ({"padding": [0.0, 0.0, 64e-9]}, None, True),
            ({**air, "airbox_hmin": 16e-9}, None, False),
            (air, {"automatic": True}, False),
            ({"padding": [0.0] * 3}, None, False),
            (None, None, False),
        ):
            with self.subTest(universe=universe, workflow=workflow):
                key, document = problem_model._fem_shared_domain_cache_document(
                    [body], hints, study_universe=universe, mesh_workflow=workflow,
                    per_object_recipes=None, object_regions=None,
                )
                document.pop("air_grading_policy", None)
                self.assertEqual(key != _document_sha256(document), changed)

    def test_meshio_cell_markers_preserve_physical_air_marker(self) -> None:
        mesh = SimpleNamespace(
            cells=[
                SimpleNamespace(
                    type="tetra",
                    data=np.zeros((3, 4), dtype=np.int32),
                )
            ],
            cell_data={"gmsh:physical": [np.asarray([7, 8, 7], dtype=np.int32)]},
            field_data={
                "magnetic": np.asarray([7, 3], dtype=np.int32),
                "air": np.asarray([8, 3], dtype=np.int32),
            },
            cell_sets={},
        )

        np.testing.assert_array_equal(
            _meshio_cell_markers(mesh, cell_type="tetra"),
            np.asarray([7, 0, 7], dtype=np.int32),
        )

    def test_meshio_cell_markers_align_multiple_tetra_blocks(self) -> None:
        mesh = SimpleNamespace(
            cells=[
                SimpleNamespace(
                    type="tetra",
                    data=np.zeros((1, 4), dtype=np.int32),
                ),
                SimpleNamespace(
                    type="triangle",
                    data=np.zeros((1, 3), dtype=np.int32),
                ),
                SimpleNamespace(
                    type="tetra",
                    data=np.zeros((2, 4), dtype=np.int32),
                ),
            ],
            cell_data={
                "gmsh:physical": [
                    np.asarray([1], dtype=np.int32),
                    np.asarray([99], dtype=np.int32),
                    np.asarray([2, 3], dtype=np.int32),
                ]
            },
            field_data={},
            cell_sets={},
        )

        np.testing.assert_array_equal(
            _meshio_cell_markers(mesh, cell_type="tetra"),
            np.asarray([1, 2, 3], dtype=np.int32),
        )

    def test_meshio_import_ignores_standard_lower_dimensional_blocks(self) -> None:
        mesh = SimpleNamespace(
            points=np.zeros((4, 3), dtype=np.float64),
            cells=[
                SimpleNamespace(type="vertex", data=np.asarray([[0]], dtype=np.int32)),
                SimpleNamespace(type="line", data=np.asarray([[0, 1]], dtype=np.int32)),
                SimpleNamespace(type="triangle", data=np.asarray([[0, 1, 2]], dtype=np.int32)),
                SimpleNamespace(type="tetra", data=np.asarray([[0, 1, 2, 3]], dtype=np.int32)),
            ],
            cell_data={},
            field_data={},
            cell_sets={},
        )
        fake_meshio = SimpleNamespace(read=lambda _path: mesh)
        with patch(
            "fullmag.meshing._gmsh_extraction._import_meshio",
            return_value=fake_meshio,
        ):
            imported = _read_mesh_file(Path("ordinary.msh"))

        self.assertEqual(imported.n_elements, 1)
        self.assertEqual(imported.n_boundary_faces, 1)

    def test_extract_quality_metrics_empty_returns_tuple(self) -> None:
        gmsh = SimpleNamespace(
            model=SimpleNamespace(
                mesh=SimpleNamespace(getElements=lambda dim: ([], [], [])),
            ),
        )

        quality, per_domain = _extract_quality_metrics(gmsh, MeshOptions())

        self.assertEqual(quality.n_elements, 0)
        self.assertIsNone(per_domain)

    def test_extract_quality_metrics_preserves_tet4_quality_channels(self) -> None:
        channels = {
            "minSICN": [0.2, 0.8],
            "gamma": [0.3, 0.9],
            "volume": [1.0, 2.0],
        }

        class _MeshApi:
            @staticmethod
            def getElements(dim: int) -> tuple[list[int], list[np.ndarray], list[np.ndarray]]:
                assert dim == 3
                return [4], [np.asarray([10, 20], dtype=np.int64)], [np.arange(8)]

            @staticmethod
            def getElementQualities(tags: list[int], metric: str) -> list[float]:
                assert tags == [10, 20]
                return channels[metric]

        gmsh = SimpleNamespace(
            model=SimpleNamespace(mesh=_MeshApi()),
            option=SimpleNamespace(getNumber=lambda _name: 0.5),
        )

        quality, by_marker = _extract_quality_metrics(
            gmsh,
            MeshOptions(per_element_quality=True),
            np.asarray([7, 7], dtype=np.int32),
        )

        self.assertEqual(quality.n_elements, 2)
        self.assertEqual(quality.gamma_element_count, 2)
        self.assertEqual(quality.element_sicn, [0.2, 0.8])
        self.assertEqual(quality.element_gamma, [0.3, 0.9])
        self.assertEqual(quality.element_volume, [1.0, 2.0])
        self.assertAlmostEqual(quality.sicn_min, 0.2)
        self.assertAlmostEqual(quality.gamma_min, 0.3)
        self.assertAlmostEqual(quality.quality_by_family["tet4"]["sicn"]["mean"], 0.5)
        self.assertIsNotNone(by_marker)
        assert by_marker is not None
        self.assertAlmostEqual(by_marker[7].gamma_min, 0.3)

    def test_extract_quality_metrics_uses_canonical_air_marker(self) -> None:
        element_blocks = {
            101: (4, 10),  # magnetic ring tetrahedron
            102: (4, 11),  # air tetrahedron
            103: (6, 20),  # magnetic prism
            104: (7, 30),  # air pyramid
        }
        group_entities = {1: [103], 2: [101], 3: [102, 104]}
        group_names = {1: "magnetic_box", 2: "magnetic_ring", 3: "air"}
        channel_values = {
            "minSICN": {10: 0.7, 11: 0.8, 20: 0.9, 30: 0.2},
            "gamma": {10: 0.4, 11: 0.6, 20: 0.5},
            "volume": {10: 1.0, 11: 2.0, 20: 3.0, 30: 4.0},
        }

        class _MeshApi:
            @staticmethod
            def getElements(
                dim: int,
                entity: int | None = None,
            ) -> tuple[list[int], list[np.ndarray], list[np.ndarray]]:
                assert dim == 3
                if entity is None:
                    return (
                        [4, 6, 7],
                        [
                            np.asarray([10, 11], dtype=np.int64),
                            np.asarray([20], dtype=np.int64),
                            np.asarray([30], dtype=np.int64),
                        ],
                        [np.zeros(8), np.zeros(6), np.zeros(5)],
                    )
                element_type, tag = element_blocks[entity]
                return (
                    [element_type],
                    [np.asarray([tag], dtype=np.int64)],
                    [np.zeros(4 if element_type == 4 else 6 if element_type == 6 else 5)],
                )

            @staticmethod
            def getElementQualities(tags: list[int], metric: str) -> list[float]:
                return [channel_values[metric][tag] for tag in tags]

        class _Model:
            mesh = _MeshApi()

            @staticmethod
            def getPhysicalGroups(dim: int) -> list[tuple[int, int]]:
                assert dim == 3
                return [(3, marker) for marker in (1, 2, 3)]

            @staticmethod
            def getPhysicalName(dim: int, marker: int) -> str:
                assert dim == 3
                return group_names[marker]

            @staticmethod
            def getEntitiesForPhysicalGroup(dim: int, marker: int) -> list[int]:
                assert dim == 3
                return group_entities[marker]

        gmsh = SimpleNamespace(
            model=_Model(),
            option=SimpleNamespace(getNumber=lambda _name: 0.5),
        )
        quality, by_marker = _extract_quality_metrics(
            gmsh,
            MeshOptions(per_element_quality=True),
        )

        self.assertIsNotNone(by_marker)
        assert by_marker is not None
        self.assertEqual(set(by_marker), {0, 1, 2})
        air_quality = by_marker[0]
        self.assertEqual(air_quality.n_elements, 2)
        self.assertAlmostEqual(air_quality.sicn_min, 0.2)
        self.assertEqual(air_quality.gamma_element_count, 1)
        self.assertEqual(
            air_quality.quality_by_family["tet4"]["sicn"]["status"],
            "available",
        )
        self.assertEqual(
            air_quality.quality_by_family["tet4"]["gamma"]["status"],
            "available",
        )
        self.assertEqual(
            air_quality.quality_by_family["pyramid5"]["sicn"]["status"],
            "available",
        )
        self.assertEqual(
            air_quality.quality_by_family["pyramid5"]["gamma"]["status"],
            "unavailable",
        )

        tet_coordinates = np.asarray(
            [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]], dtype=np.float64
        )
        prism_coordinates = np.asarray(
            [
                [0, 0, 0], [1, 0, 0], [0, 1, 0],
                [0, 0, 1], [1, 0, 1], [0, 1, 1],
            ],
            dtype=np.float64,
        ) + [6, 0, 0]
        pyramid_coordinates = np.asarray(
            [[7, -1, 0], [9, -1, 0], [9, 1, 0], [7, 1, 0], [8, 0, 1]],
            dtype=np.float64,
        )
        nodes = np.concatenate(
            [
                tet_coordinates,
                tet_coordinates + [3, 0, 0],
                prism_coordinates,
                pyramid_coordinates,
            ]
        )
        mesh = MeshData(
            nodes=nodes,
            cell_types=np.asarray(["tet4", "tet4", "prism6", "pyramid5"]),
            cell_offsets=np.asarray([0, 4, 8, 14, 19], dtype=np.int64),
            cell_nodes=np.arange(19, dtype=np.int32),
            element_markers=np.asarray([2, 0, 1, 0], dtype=np.int32),
            facet_types=np.asarray([], dtype=np.str_),
            facet_roles=np.asarray([], dtype=np.str_),
            facet_offsets=np.asarray([0], dtype=np.int64),
            facet_nodes=np.asarray([], dtype=np.int32),
            boundary_markers=np.asarray([], dtype=np.int32),
            cell_global_ordinals=np.arange(4, dtype=np.int64),
            facet_global_ordinals=np.asarray([], dtype=np.int64),
            quality=quality,
            per_domain_quality=by_marker,
        )
        mesh_ir = mesh.to_ir("mixed")
        self.assertNotIn("per_domain_quality", mesh_ir)
        statistics = mesh_ir["mesh_statistics"]
        air_scope = next(
            scope for scope in statistics["scopes"] if scope["marker"] == 0
        )
        self.assertAlmostEqual(air_scope["sicn"]["min"], 0.2)
        self.assertIsNone(air_scope["gamma"])
        self.assertEqual(air_scope["quality_by_family"]["tet4"]["source"], "gmsh")
        self.assertEqual(
            air_scope["quality_by_family"]["pyramid5"]["sicn"]["status"],
            "available",
        )
        self.assertEqual(
            air_scope["quality_by_family"]["pyramid5"]["gamma"]["status"],
            "unavailable",
        )

    def test_extract_quality_metrics_rejects_missing_and_nonfinite_channels(self) -> None:
        def extract(responses: dict[str, list[float]]) -> None:
            class _MeshApi:
                @staticmethod
                def getElements(dim: int) -> tuple[list[int], list[np.ndarray], list[np.ndarray]]:
                    assert dim == 3
                    return [4], [np.asarray([10, 20], dtype=np.int64)], [np.arange(8)]

                @staticmethod
                def getElementQualities(tags: list[int], metric: str) -> list[float]:
                    assert tags == [10, 20]
                    return responses[metric]

            gmsh = SimpleNamespace(
                model=SimpleNamespace(mesh=_MeshApi()),
                option=SimpleNamespace(getNumber=lambda _name: 0.5),
            )
            _extract_quality_metrics(
                gmsh,
                MeshOptions(per_element_quality=False),
                np.asarray([0, 1], dtype=np.int32),
            )

        valid_prefix = {"minSICN": [0.2, 0.8], "gamma": [0.3, 0.9]}
        malformed = (
            ({**valid_prefix, "minSICN": []}, "minSICN", 0, ()),
            ({**valid_prefix, "minSICN": [0.2, float("nan")]}, "minSICN", 2, (1,)),
            ({**valid_prefix, "gamma": []}, "gamma", 0, ()),
            ({**valid_prefix, "volume": [1.0, float("inf")]}, "volume", 2, (1,)),
        )
        for responses, channel, actual_count, nonfinite_indices in malformed:
            with self.subTest(channel=channel, responses=responses):
                with self.assertRaises(GmshQualityExtractionError) as caught:
                    extract(responses)
                self.assertEqual(caught.exception.channel, channel)
                self.assertEqual(caught.exception.actual_count, actual_count)
                self.assertEqual(caught.exception.nonfinite_indices, nonfinite_indices)

    def test_meshdata_validate_strict_rejects_degenerate_tets(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [2.0, 0.0, 0.0],
                    [3.0, 0.0, 0.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.zeros((0, 3), dtype=np.int32),
            boundary_markers=np.zeros((0,), dtype=np.int32),
        )

        with self.assertRaisesRegex(ValueError, "degenerate tet4 Jacobian"):
            mesh.validate_strict()

    def test_drop_degenerate_tetrahedra_removes_only_invalid_elements(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [0.25, 0.25, 0.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 3],
                    [0, 1, 2, 4],
                ],
                dtype=np.int32,
            ),
            element_markers=np.asarray([7, 8], dtype=np.int32),
            boundary_faces=np.zeros((0, 3), dtype=np.int32),
            boundary_markers=np.zeros((0,), dtype=np.int32),
        )
        fallbacks: list[str] = []

        cleaned = _drop_degenerate_tetrahedra(
            mesh,
            context="test mesh",
            fallbacks_triggered=fallbacks,
        )

        cleaned.validate_strict()
        self.assertEqual(cleaned.elements.tolist(), [[0, 1, 2, 3]])
        self.assertEqual(cleaned.element_markers.tolist(), [7])
        self.assertEqual(fallbacks, ["shared_domain_degenerate_tetra_cleanup"])

    def test_drop_degenerate_tetrahedra_leaves_valid_mixed_mesh_unchanged(self) -> None:
        mesh = MeshData(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [2.0, 0.0, 0.0],
                    [3.0, 0.0, 0.0],
                    [2.0, 1.0, 0.0],
                    [2.0, 0.0, 1.0],
                    [3.0, 0.0, 1.0],
                    [2.0, 1.0, 1.0],
                ],
                dtype=np.float64,
            ),
            cell_types=np.asarray(["tet4", "prism6"]),
            cell_offsets=np.asarray([0, 4, 10]),
            cell_nodes=np.asarray([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
            element_markers=np.asarray([0, 1]),
            facet_types=np.asarray([], dtype=np.str_),
            facet_roles=np.asarray([], dtype=np.str_),
            facet_offsets=np.asarray([0]),
            facet_nodes=np.asarray([], dtype=np.int32),
            boundary_markers=np.asarray([], dtype=np.int32),
            cell_global_ordinals=np.asarray([0, 1]),
            facet_global_ordinals=np.asarray([], dtype=np.int64),
        )

        cleaned = _drop_degenerate_tetrahedra(
            mesh,
            context="valid mixed mesh",
            fallbacks_triggered=[],
        )

        self.assertIs(cleaned, mesh)

    def test_mixed_mesh_statistics_include_prism_geometry(self) -> None:
        mesh = MeshData(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 0.0, 1.0],
                    [0.0, 1.0, 1.0],
                ],
                dtype=np.float64,
            ),
            cell_types=np.asarray(["prism6"]),
            cell_offsets=np.asarray([0, 6]),
            cell_nodes=np.asarray([0, 1, 2, 3, 4, 5]),
            element_markers=np.asarray([1]),
            facet_types=np.asarray([], dtype=np.str_),
            facet_roles=np.asarray([], dtype=np.str_),
            facet_offsets=np.asarray([0]),
            facet_nodes=np.asarray([], dtype=np.int32),
            boundary_markers=np.asarray([], dtype=np.int32),
            cell_global_ordinals=np.asarray([0]),
            facet_global_ordinals=np.asarray([], dtype=np.int64),
        )

        statistics = mesh.statistics_ir("shared_domain")
        self.assertIsNotNone(statistics)
        assert statistics is not None
        self.assertEqual(statistics["global"]["element_count"], 1)
        self.assertEqual(statistics["global"]["node_count"], 6)
        self.assertAlmostEqual(statistics["global"]["volume"]["total"], 0.5)
        self.assertAlmostEqual(statistics["global"]["edge_length"]["min"], 1.0)
        self.assertAlmostEqual(
            statistics["global"]["edge_length"]["max"], np.sqrt(2.0)
        )
        prism = statistics["global"]["quality_by_family"]["prism6"]
        self.assertEqual(prism["cell_count"], 1)
        self.assertEqual(prism["gamma"]["status"], "unavailable")
        self.assertEqual(
            prism["mixed_topology_scaled_jacobian"]["status"], "unavailable"
        )

    def _regular_mixed_quality_statistics_mesh(
        self,
        *,
        invert_tet: bool = False,
        flatten_pyramid: bool = False,
        quality: MeshQualityReport | None = None,
        per_domain_quality: dict[int, MeshQualityReport] | None = None,
        families: tuple[str, ...] = ("tet4", "prism6", "pyramid5", "hex8"),
        family_markers: dict[str, int] | None = None,
    ) -> MeshData:
        coordinates_by_family = {
            "tet4": np.asarray(
                [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]],
                dtype=np.float64,
            ),
            "prism6": np.asarray(
                [[4, 0, 0], [5, 0, 0], [4, 1, 0], [4, 0, 1], [5, 0, 1], [4, 1, 1]],
                dtype=np.float64,
            ),
            "pyramid5": np.asarray(
                [[7, -1, 0], [9, -1, 0], [9, 1, 0], [7, 1, 0], [8, 0, 1]],
                dtype=np.float64,
            ),
            "hex8": np.asarray(
                [
                    [12, 0, 0], [13, 0, 0], [13, 1, 0], [12, 1, 0],
                    [12, 0, 1], [13, 0, 1], [13, 1, 1], [12, 1, 1],
                ],
                dtype=np.float64,
            ),
        }
        if flatten_pyramid:
            coordinates_by_family["pyramid5"][-1, 2] = 0.0
        local_facets = {
            "tet4": ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3)),
            "prism6": (
                (0, 1, 2), (3, 5, 4), (0, 3, 4, 1), (1, 4, 5, 2), (2, 5, 3, 0),
            ),
            "pyramid5": (
                (0, 3, 2, 1), (0, 1, 4), (1, 2, 4), (2, 3, 4), (3, 0, 4),
            ),
            "hex8": (
                (0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4),
                (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7),
            ),
        }
        cell_types: list[str] = []
        cell_offsets = [0]
        cell_nodes: list[int] = []
        facet_types: list[str] = []
        facet_roles: list[str] = []
        facet_offsets = [0]
        facet_nodes: list[int] = []
        nodes: list[NDArray[np.float64]] = []
        element_markers: list[int] = []
        markers_by_family = family_markers or {
            "tet4": 0,
            "prism6": 1,
            "pyramid5": 2,
            "hex8": 3,
        }
        for family in families:
            marker = markers_by_family[family]
            coordinates = coordinates_by_family[family]
            node_start = sum(block.shape[0] for block in nodes)
            nodes.append(coordinates)
            local_nodes = list(range(node_start, node_start + len(coordinates)))
            if family == "tet4" and invert_tet:
                local_nodes[1], local_nodes[2] = local_nodes[2], local_nodes[1]
            cell_types.append(family)
            cell_nodes.extend(local_nodes)
            cell_offsets.append(len(cell_nodes))
            element_markers.append(marker)
            for face in local_facets[family]:
                face_nodes = [local_nodes[index] for index in face]
                facet_types.append("tri3" if len(face_nodes) == 3 else "quad4")
                facet_roles.append("exterior")
                facet_nodes.extend(face_nodes)
                facet_offsets.append(len(facet_nodes))
        return MeshData(
            nodes=np.concatenate(nodes, axis=0),
            cell_types=np.asarray(cell_types, dtype=np.str_),
            cell_offsets=np.asarray(cell_offsets, dtype=np.int64),
            cell_nodes=np.asarray(cell_nodes, dtype=np.int32),
            element_markers=np.asarray(element_markers, dtype=np.int32),
            facet_types=np.asarray(facet_types, dtype=np.str_),
            facet_roles=np.asarray(facet_roles, dtype=np.str_),
            facet_offsets=np.asarray(facet_offsets, dtype=np.int64),
            facet_nodes=np.asarray(facet_nodes, dtype=np.int32),
            boundary_markers=np.ones(len(facet_types), dtype=np.int32),
            cell_global_ordinals=np.arange(len(cell_types), dtype=np.int64),
            facet_global_ordinals=np.arange(len(facet_types), dtype=np.int64),
            quality=quality,
            per_domain_quality=per_domain_quality,
        )

    def test_mixed_mesh_statistics_cover_supported_families_and_marker_scopes(self) -> None:
        mesh = self._regular_mixed_quality_statistics_mesh()

        statistics = mesh.statistics_ir("mixed")

        self.assertIsNotNone(statistics)
        assert statistics is not None
        global_scope = statistics["global"]
        self.assertEqual(global_scope["element_count"], 4)
        self.assertEqual(global_scope["node_count"], 23)
        self.assertEqual(global_scope["boundary_face_count"], 20)
        self.assertAlmostEqual(global_scope["volume"]["total"], 3.0)
        self.assertEqual(
            sum(bin_["count"] for bin_ in global_scope["volume"]["histogram"]),
            global_scope["element_count"],
        )
        # Canonical cell edges exclude the unit hex's sqrt(3) body diagonal.
        self.assertAlmostEqual(global_scope["edge_length"]["max"], 2.0)
        self.assertEqual(
            sum(bin_["count"] for bin_ in global_scope["edge_length"]["histogram"]),
            35,
        )
        self.assertEqual(
            set(global_scope["quality_by_family"]),
            {"tet4", "prism6", "pyramid5", "hex8"},
        )
        for family in ("tet4", "prism6", "pyramid5", "hex8"):
            row = global_scope["quality_by_family"][family]
            self.assertEqual(row["sicn"]["status"], "unavailable")
            self.assertEqual(row["gamma"]["status"], "unavailable")
            self.assertEqual(
                row["mixed_topology_scaled_jacobian"]["status"], "unavailable"
            )

        airbox = next(scope for scope in statistics["scopes"] if scope["marker"] == 0)
        object_scope = next(scope for scope in statistics["scopes"] if scope["marker"] == 1)
        other_scope = next(scope for scope in statistics["scopes"] if scope["marker"] == 2)
        hex_scope = next(scope for scope in statistics["scopes"] if scope["marker"] == 3)
        self.assertEqual(airbox["label"], "Airbox")
        self.assertEqual(airbox["element_count"], 1)
        self.assertEqual(airbox["node_count"], 4)
        self.assertEqual(airbox["boundary_face_count"], 4)
        self.assertAlmostEqual(airbox["volume"]["total"], 1.0 / 6.0)
        self.assertEqual(set(airbox["quality_by_family"]), {"tet4"})
        self.assertEqual(object_scope["element_count"], 1)
        self.assertEqual(object_scope["node_count"], 6)
        self.assertEqual(object_scope["boundary_face_count"], 5)
        self.assertAlmostEqual(object_scope["volume"]["total"], 0.5)
        self.assertAlmostEqual(object_scope["edge_length"]["max"], np.sqrt(2.0))
        self.assertEqual(
            sum(bin_["count"] for bin_ in object_scope["volume"]["histogram"]),
            object_scope["element_count"],
        )
        self.assertEqual(
            sum(bin_["count"] for bin_ in object_scope["edge_length"]["histogram"]),
            9,
        )
        self.assertEqual(other_scope["element_count"], 1)
        self.assertEqual(other_scope["node_count"], 5)
        self.assertEqual(other_scope["boundary_face_count"], 5)
        self.assertAlmostEqual(other_scope["volume"]["total"], 4.0 / 3.0)
        self.assertEqual(set(other_scope["quality_by_family"]), {"pyramid5"})
        self.assertEqual(hex_scope["element_count"], 1)
        self.assertEqual(hex_scope["node_count"], 8)
        self.assertEqual(hex_scope["boundary_face_count"], 6)
        self.assertAlmostEqual(hex_scope["volume"]["total"], 1.0)
        self.assertAlmostEqual(hex_scope["edge_length"]["max"], 1.0)
        self.assertEqual(set(hex_scope["quality_by_family"]), {"hex8"})
        self.assertEqual(
            airbox["characteristic_size"]["definition"],
            "volume_equivalent_regular_tetrahedron",
        )

    def test_legacy_per_domain_quality_is_all_or_nothing_for_mixed_markers(self) -> None:
        def metric(value: float) -> dict[str, object]:
            return {
                "status": "available",
                "source": "gmsh",
                "min": value,
                "p05": value,
                "mean": value,
                "max": value,
            }

        def report(
            family: str,
            value: float,
            *,
            gamma_element_count: int,
            n_elements: int = 1,
            quality_source: str = "gmsh",
        ) -> MeshQualityReport:
            gamma = (
                metric(value)
                if family in {"tet4", "prism6"}
                else {"status": "unavailable", "reason": "Gmsh gamma is undefined."}
            )
            return MeshQualityReport(
                n_elements=n_elements,
                sicn_min=value,
                sicn_max=value,
                sicn_mean=value,
                sicn_p5=value,
                sicn_histogram=[0] * 20,
                gamma_min=value,
                gamma_mean=value,
                gamma_histogram=[0] * 20,
                volume_min=1.0 / 6.0,
                volume_max=1.0 / 6.0,
                volume_mean=1.0 / 6.0,
                volume_std=0.0,
                avg_quality=value,
                quality_source=quality_source,
                gamma_element_count=gamma_element_count,
                quality_by_family={
                    family: {
                        "cell_count": n_elements,
                        "source": "gmsh",
                        "sicn": metric(value),
                        "gamma": gamma,
                    }
                },
            )

        mixed_partial = self._regular_mixed_quality_statistics_mesh(
            families=("pyramid5", "tet4"),
            family_markers={"pyramid5": 0, "tet4": 1},
            per_domain_quality={
                0: report("pyramid5", 0.6, gamma_element_count=0),
                1: report("tet4", 0.9, gamma_element_count=1),
            },
        )

        partial_payload = mixed_partial.to_ir("mixed_partial_gamma")

        self.assertNotIn("per_domain_quality", partial_payload)
        partial_scopes = {
            scope["marker"]: scope
            for scope in partial_payload["mesh_statistics"]["scopes"]
            if scope["marker"] is not None
        }
        pyramid_quality = partial_scopes[0]["quality_by_family"]["pyramid5"]
        tet_quality = partial_scopes[1]["quality_by_family"]["tet4"]
        self.assertEqual(pyramid_quality["sicn"]["status"], "available")
        self.assertEqual(pyramid_quality["gamma"]["status"], "unavailable")
        self.assertEqual(tet_quality["sicn"]["status"], "available")
        self.assertEqual(tet_quality["gamma"]["status"], "available")

        all_supported = self._regular_mixed_quality_statistics_mesh(
            families=("prism6", "tet4"),
            family_markers={"prism6": 0, "tet4": 1},
            per_domain_quality={
                0: report("prism6", 0.8, gamma_element_count=1),
                1: report("tet4", 0.9, gamma_element_count=1),
            },
        )

        supported_payload = all_supported.to_ir("all_supported_gamma")

        self.assertEqual(
            set(supported_payload["per_domain_quality"]),
            {"0", "1"},
        )

        legacy_tet = self._regular_mixed_quality_statistics_mesh(
            families=("tet4",),
            family_markers={"tet4": 0},
            per_domain_quality={
                0: report("tet4", 0.9, gamma_element_count=None),
            },
        )
        self.assertEqual(
            set(legacy_tet.to_ir("legacy_tet")["per_domain_quality"]),
            {"0"},
        )

        incomplete_reports = {
            "missing_marker": {0: report("prism6", 0.8, gamma_element_count=1)},
            "extra_marker": {
                0: report("prism6", 0.8, gamma_element_count=1),
                1: report("tet4", 0.9, gamma_element_count=1),
                2: report("tet4", 0.9, gamma_element_count=1),
            },
            "partial_gamma": {
                0: report("prism6", 0.8, gamma_element_count=0),
                1: report("tet4", 0.9, gamma_element_count=1),
            },
            "non_gmsh_source": {
                0: report(
                    "prism6",
                    0.8,
                    gamma_element_count=1,
                    quality_source="swept_topology_proxy",
                ),
                1: report("tet4", 0.9, gamma_element_count=1),
            },
            "misaligned_count": {
                0: report("prism6", 0.8, gamma_element_count=1),
                1: report("tet4", 0.9, gamma_element_count=2, n_elements=2),
            },
        }
        for case, reports in incomplete_reports.items():
            with self.subTest(case=case):
                mesh = self._regular_mixed_quality_statistics_mesh(
                    families=("prism6", "tet4"),
                    family_markers={"prism6": 0, "tet4": 1},
                    per_domain_quality=reports,
                )
                self.assertNotIn("per_domain_quality", mesh.to_ir(case))

    def test_mixed_mesh_statistics_count_inverted_and_degenerate_cells(self) -> None:
        mesh = self._regular_mixed_quality_statistics_mesh(
            invert_tet=True,
            flatten_pyramid=True,
        )

        statistics = mesh.statistics_ir("mixed")

        self.assertIsNotNone(statistics)
        assert statistics is not None
        self.assertEqual(statistics["global"]["inverted_count"], 2)
        self.assertEqual(statistics["global"]["degenerate_count"], 1)
        self.assertAlmostEqual(statistics["global"]["volume"]["total"], 5.0 / 3.0)

    def test_mesh_statistics_volume_histogram_preserves_tiny_si_values(self) -> None:
        first_tet = np.asarray(
            [[0, 0, 0], [1e-9, 0, 0], [0, 1e-9, 0], [0, 0, 1e-9]],
            dtype=np.float64,
        )
        second_tet = np.asarray(
            [[0, 0, 0], [2e-9, 0, 0], [0, 2e-9, 0], [0, 0, 2e-9]],
            dtype=np.float64,
        ) + np.asarray([5e-9, 0, 0], dtype=np.float64)
        mesh = MeshData.from_legacy_tet4(
            nodes=np.concatenate((first_tet, second_tet), axis=0),
            elements=np.asarray([[0, 1, 2, 3], [4, 5, 6, 7]], dtype=np.int32),
            element_markers=np.asarray([0, 0], dtype=np.int32),
            boundary_faces=np.zeros((0, 3), dtype=np.int32),
            boundary_markers=np.zeros((0,), dtype=np.int32),
        )

        statistics = mesh.statistics_ir("tiny_tet")

        self.assertIsNotNone(statistics)
        assert statistics is not None
        global_scope = statistics["global"]
        volume_bins = global_scope["volume"]["histogram"]
        self.assertEqual(
            sum(bin_["count"] for bin_ in volume_bins),
            global_scope["element_count"],
        )
        self.assertEqual(sum(bin_["count"] > 0 for bin_ in volume_bins), 2)
        self.assertGreater(global_scope["volume"]["min"], 0.0)
        self.assertLess(global_scope["volume"]["max"], 1e-25)
        self.assertEqual(
            sum(bin_["count"] for bin_ in global_scope["edge_length"]["histogram"]),
            12,
        )

    def test_mixed_certificate_quality_is_scope_count_aligned(self) -> None:
        regular_tet = np.asarray(
            [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]],
            dtype=np.float64,
        )
        skew_tet = np.asarray(
            [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 0, 1]],
            dtype=np.float64,
        )
        cell_quality = np.asarray(
            [
                _mixed_cell_scaled_jacobians("tet4", regular_tet)[0],
                _mixed_cell_scaled_jacobians("tet4", skew_tet)[0],
            ],
            dtype=np.float64,
        )
        self.assertNotAlmostEqual(float(cell_quality[0]), float(cell_quality[1]))
        certificate = SimpleNamespace(
            quality_metric="mixed_topology_scaled_jacobian.v1",
            scaled_jacobian_minima_by_family={"tet4": float(np.min(cell_quality))},
            scaled_jacobian_p05_by_family={
                "tet4": float(np.percentile(cell_quality, 5.0))
            },
            cell_family_counts_by_marker={
                0: {"tet4": 1},
                2: {"tet4": 1},
            },
            schema_version="mixed_topology_certificate.v2",
            topology_fingerprint="sha256:abc",
        )
        mesh = SimpleNamespace(
            mixed_layer_topology_certificate=certificate,
            cell_types=np.asarray(["tet4", "tet4"], dtype=np.str_),
            element_markers=np.asarray([0, 2], dtype=np.int32),
        )

        for marker in (0, 2):
            family_quality = _certificate_scaled_jacobian_for_scope(
                mesh, "tet4", marker
            )
            self.assertEqual(family_quality["status"], "unavailable")
            self.assertNotIn("p05", family_quality)
            self.assertIn("mesh-wide", family_quality["reason"])

        mesh.element_markers[:] = 0
        certificate.cell_family_counts_by_marker = {0: {"tet4": 2}}
        family_quality = _certificate_scaled_jacobian_for_scope(mesh, "tet4", 0)
        self.assertEqual(family_quality["status"], "available")
        self.assertEqual(family_quality["certificate_fingerprint"], "sha256:abc")
        self.assertAlmostEqual(
            family_quality["p05"], float(np.percentile(cell_quality, 5.0))
        )

        certificate.cell_family_counts_by_marker[0]["tet4"] = 3
        family_quality = _certificate_scaled_jacobian_for_scope(mesh, "tet4", 0)
        self.assertEqual(family_quality["status"], "unavailable")

    def test_mixed_family_quality_rejects_stale_preaggregated_counts(self) -> None:
        def metric(value: float) -> dict[str, object]:
            return {
                "status": "available",
                "source": "gmsh",
                "min": value,
                "p05": value,
                "mean": value,
                "max": value,
            }

        stale_family_summary = {
            "cell_count": 2,
            "source": "gmsh",
            "sicn": metric(0.99),
            "gamma": metric(0.99),
        }

        def report(n_elements: int) -> MeshQualityReport:
            return MeshQualityReport(
                n_elements=n_elements,
                sicn_min=0.99,
                sicn_max=0.99,
                sicn_mean=0.99,
                sicn_p5=0.99,
                sicn_histogram=[0] * 20,
                gamma_min=0.99,
                gamma_mean=0.99,
                gamma_histogram=[0] * 20,
                volume_min=1.0 / 6.0,
                volume_max=4.0 / 3.0,
                volume_mean=0.75,
                volume_std=0.0,
                avg_quality=0.99,
                gamma_element_count=n_elements,
                quality_by_family={"prism6": stale_family_summary},
            )

        mesh = self._regular_mixed_quality_statistics_mesh(
            quality=report(4),
            per_domain_quality={1: report(1)},
        )

        statistics = mesh.statistics_ir("mixed")

        self.assertIsNotNone(statistics)
        assert statistics is not None
        global_prism = statistics["global"]["quality_by_family"]["prism6"]
        object_scope = next(scope for scope in statistics["scopes"] if scope["marker"] == 1)
        scoped_prism = object_scope["quality_by_family"]["prism6"]
        for row in (global_prism, scoped_prism):
            self.assertEqual(row["cell_count"], 1)
            for metric_name in ("sicn", "gamma"):
                self.assertEqual(row[metric_name]["status"], "unavailable")
                self.assertNotIn("min", row[metric_name])
                self.assertIn("reports 2 cells", row[metric_name]["reason"])

    def test_gmsh_mixed_family_quality_preserves_metric_availability_by_marker(self) -> None:
        element_types = [4, 6, 7, 5]
        element_tags = [
            np.asarray([10], dtype=np.int64),
            np.asarray([11, 12], dtype=np.int64),
            np.asarray([13], dtype=np.int64),
            np.asarray([14], dtype=np.int64),
        ]
        quality_values = {
            "minSICN": {10: 0.9, 11: 0.8, 12: 0.6, 13: 0.7, 14: 0.5},
            "gamma": {10: 0.9, 11: 0.7, 12: 0.5},
            "volume": {10: 1.0 / 6.0, 11: 0.5, 12: 0.5, 13: 4.0 / 3.0, 14: 1.0},
        }
        quality_calls: list[tuple[tuple[int, ...], str]] = []

        class _MeshApi:
            @staticmethod
            def getElements(dim: int) -> tuple[list[int], list[np.ndarray], list[np.ndarray]]:
                assert dim == 3
                return element_types, element_tags, [
                    np.asarray([], dtype=np.int64)
                ] * len(element_types)

            @staticmethod
            def getElementQualities(tags: list[int], metric: str) -> list[float]:
                quality_calls.append((tuple(tags), metric))
                return [quality_values[metric][int(tag)] for tag in tags]

        gmsh = SimpleNamespace(
            model=SimpleNamespace(mesh=_MeshApi()),
            option=SimpleNamespace(getNumber=lambda name: 0.75 if name == "Mesh.AvgQuality" else 0.0),
        )
        markers = np.asarray([0, 0, 1, 0, 0], dtype=np.int32)

        quality, by_marker = _extract_quality_metrics(
            gmsh,
            MeshOptions(per_element_quality=True),
            markers,
        )

        self.assertEqual(quality.gamma_element_count, 3)
        self.assertIsNone(quality.element_gamma)
        self.assertEqual(quality.quality_by_family["hex8"]["sicn"]["status"], "available")
        self.assertEqual(quality.quality_by_family["pyramid5"]["gamma"]["status"], "unavailable")
        self.assertAlmostEqual(quality.quality_by_family["prism6"]["sicn"]["mean"], 0.7)
        self.assertIn(((10, 11, 12, 13, 14), "minSICN"), quality_calls)
        self.assertIn(((10, 11, 12), "gamma"), quality_calls)
        self.assertNotIn(((10, 11, 12, 13, 14), "gamma"), quality_calls)
        self.assertIsNotNone(by_marker)
        assert by_marker is not None
        self.assertAlmostEqual(
            by_marker[0].quality_by_family["prism6"]["sicn"]["mean"], 0.8
        )
        self.assertAlmostEqual(
            by_marker[1].quality_by_family["prism6"]["sicn"]["mean"], 0.6
        )
        self.assertEqual(by_marker[0].gamma_element_count, 2)
        self.assertEqual(by_marker[0].quality_by_family["pyramid5"]["gamma"]["status"], "unavailable")

    def test_mixed_quality_summaries_roundtrip_json_without_nonfinite_values(self) -> None:
        def metric(value: float) -> dict[str, object]:
            return {
                "status": "available",
                "source": "gmsh",
                "min": value,
                "p05": value,
                "mean": value,
                "max": value,
                "threshold": 0.1,
                "below_threshold_count": 0,
                "below_threshold_fraction": 0.0,
                "histogram": [],
            }

        quality_by_family = {
            family: {
                "cell_count": 1,
                "source": "gmsh",
                "sicn": metric(value),
                "gamma": (
                    metric(0.7)
                    if family in {"tet4", "prism6"}
                    else {"status": "unavailable", "reason": "Gmsh gamma is undefined."}
                ),
            }
            for family, value in (
                ("tet4", 0.9),
                ("prism6", 0.8),
                ("pyramid5", 0.7),
                ("hex8", 0.6),
            )
        }
        quality = MeshQualityReport(
            n_elements=4,
            sicn_min=0.6,
            sicn_max=0.9,
            sicn_mean=0.75,
            sicn_p5=0.63,
            sicn_histogram=[0] * 20,
            gamma_min=0.7,
            gamma_mean=0.7,
            gamma_histogram=[0] * 20,
            volume_min=1.0 / 6.0,
            volume_max=4.0 / 3.0,
            volume_mean=0.75,
            volume_std=0.0,
            avg_quality=0.75,
            gamma_element_count=2,
            quality_by_family=quality_by_family,
        )
        mesh = self._regular_mixed_quality_statistics_mesh(quality=quality)

        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "mixed.json"
            mesh.save(path)
            loaded = MeshData.load(path)

        self.assertIsNotNone(loaded.quality)
        assert loaded.quality is not None
        self.assertEqual(loaded.quality.gamma_element_count, 2)
        self.assertEqual(loaded.quality.quality_by_family, quality_by_family)
        payload = loaded.to_ir("mixed")
        family_stats = payload["mesh_statistics"]["global"]["quality_by_family"]
        self.assertAlmostEqual(family_stats["tet4"]["sicn"]["p05"], 0.9)
        self.assertEqual(family_stats["hex8"]["gamma"]["status"], "unavailable")
        json.dumps(payload, allow_nan=False)

    def test_mixed_volume_size_options_disable_boundary_extension(self) -> None:
        from fullmag.meshing import _gmsh_swept

        calls: list[tuple[str, float]] = []

        class _Option:
            @staticmethod
            def setNumber(name: str, value: float) -> None:
                calls.append((name, value))

        gmsh = SimpleNamespace(option=_Option())

        _gmsh_swept._set_mixed_volume_mesh_size_options(
            gmsh,
            maximum_element_size_scaled=8.0,
        )

        self.assertIn(("Mesh.MeshSizeFromPoints", 1), calls)
        self.assertIn(("Mesh.MeshSizeExtendFromBoundary", 0), calls)
        self.assertIn(("Mesh.CharacteristicLengthMax", 8.0), calls)

    def test_drop_degenerate_tetrahedra_rejects_invalid_mixed_cell_families(self) -> None:
        reference_cells = {
            "prism6": np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 0.0, 1.0],
                    [0.0, 1.0, 1.0],
                ],
                dtype=np.float64,
            ),
            "pyramid5": np.asarray(
                [
                    [-1.0, -1.0, 0.0],
                    [1.0, -1.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [-1.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                dtype=np.float64,
            ),
        }
        reversed_order = {
            "prism6": [0, 2, 1, 3, 5, 4],
            "pyramid5": [0, 3, 2, 1, 4],
        }
        tet = np.asarray(
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            dtype=np.float64,
        )

        for family, coordinates in reference_cells.items():
            for failure, family_coordinates in (
                ("degenerate", coordinates * np.asarray([1.0, 1.0, 0.0])),
                ("negative", coordinates[reversed_order[family]]),
            ):
                with self.subTest(family=family, failure=failure):
                    shifted = family_coordinates + np.asarray([3.0, 0.0, 0.0])
                    arity = shifted.shape[0]
                    mesh = MeshData(
                        nodes=np.concatenate([tet, shifted]),
                        cell_types=np.asarray(["tet4", family]),
                        cell_offsets=np.asarray([0, 4, 4 + arity]),
                        cell_nodes=np.arange(4 + arity, dtype=np.int32),
                        element_markers=np.asarray([0, 1]),
                        facet_types=np.asarray([], dtype=np.str_),
                        facet_roles=np.asarray([], dtype=np.str_),
                        facet_offsets=np.asarray([0]),
                        facet_nodes=np.asarray([], dtype=np.int32),
                        boundary_markers=np.asarray([], dtype=np.int32),
                        cell_global_ordinals=np.asarray([0, 1]),
                        facet_global_ordinals=np.asarray([], dtype=np.int64),
                    )

                    with self.assertRaisesRegex(
                        ValueError,
                        rf"{failure} {family} Jacobian",
                    ):
                        _drop_degenerate_tetrahedra(
                            mesh,
                            context="invalid mixed mesh",
                            fallbacks_triggered=[],
                        )

    def test_drop_degenerate_tetrahedra_removes_orphan_boundary_faces(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [2.0, 0.0, 0.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 3],
                    [0, 1, 2, 4],
                ],
                dtype=np.int32,
            ),
            element_markers=np.asarray([7, 8], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 3],
                    [0, 1, 4],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([11, 12], dtype=np.int32),
        )

        cleaned = _drop_degenerate_tetrahedra(
            mesh,
            context="test mesh",
            fallbacks_triggered=[],
        )

        cleaned.validate_strict()
        self.assertEqual(cleaned.boundary_faces.tolist(), [[0, 1, 3]])
        self.assertEqual(cleaned.boundary_markers.tolist(), [11])

    def test_sanitize_surface_mesh_for_stl_export_removes_duplicate_and_degenerate_faces(self) -> None:
        class _FakeSurface:
            def __init__(self) -> None:
                self.vertices = np.asarray(
                    [
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0],
                        [0.0, 0.0, 1.0],
                    ],
                    dtype=np.float64,
                )
                self.faces = np.asarray(
                    [
                        [0, 1, 2],
                        [2, 1, 0],
                        [0, 0, 3],
                        [0, 2, 3],
                    ],
                    dtype=np.int64,
                )
                self.merge_vertices_digits: int | None = None
                self.remove_unreferenced_vertices_called = 0

            def copy(self) -> "_FakeSurface":
                return self

            def merge_vertices(self, *, digits_vertex: int) -> None:
                self.merge_vertices_digits = digits_vertex

            def remove_unreferenced_vertices(self) -> None:
                self.remove_unreferenced_vertices_called += 1

            def update_faces(self, keep_indices: np.ndarray) -> None:
                self.faces = self.faces[keep_indices]

        surface = _FakeSurface()

        sanitized = _sanitize_surface_mesh_for_stl_export(surface)

        self.assertIs(sanitized, surface)
        self.assertEqual(surface.merge_vertices_digits, 15)
        self.assertEqual(surface.remove_unreferenced_vertices_called, 2)
        np.testing.assert_array_equal(
            surface.faces,
            np.asarray([[0, 1, 2], [0, 2, 3]], dtype=np.int64),
        )

    def test_meshdata_validate_strict_honors_explicit_fem_topology_floor(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [9.0e-11, 0.0, 0.0],
                    [0.0, 9.0e-11, 0.0],
                    [0.0, 0.0, 9.0e-11],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.zeros((0, 3), dtype=np.int32),
            boundary_markers=np.zeros((0,), dtype=np.int32),
        )

        with self.assertRaisesRegex(ValueError, "degenerate tet4 Jacobian"):
            mesh.validate_strict(eps_volume=FEM_TOPOLOGY_VOLUME_EPS)

    def test_meshdata_oriented_copy_flips_negative_tets(self) -> None:
        quality = MeshQualityReport(
            n_elements=1,
            sicn_min=-0.5,
            sicn_max=-0.5,
            sicn_mean=-0.5,
            sicn_p5=-0.5,
            sicn_histogram=[0] * 20,
            gamma_min=0.25,
            gamma_mean=0.25,
            gamma_histogram=[0] * 20,
            volume_min=1.0 / 6.0,
            volume_max=1.0 / 6.0,
            volume_mean=1.0 / 6.0,
            volume_std=0.0,
            avg_quality=-0.5,
            element_sicn=[-0.5],
        )
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [0.0, 1.0, 0.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.zeros((0, 3), dtype=np.int32),
            boundary_markers=np.zeros((0,), dtype=np.int32),
            quality=quality,
            per_domain_quality={1: quality},
        )

        oriented = mesh.oriented_copy()
        oriented.validate_strict()
        self.assertEqual(oriented.elements.tolist(), [[0, 1, 3, 2]])
        self.assertIsNone(oriented.quality)
        self.assertIsNone(oriented.per_domain_quality)

    @staticmethod
    def _partition_tetra_counts(
        mesh: MeshData,
        region_markers: list[dict[str, object]],
    ) -> dict[str, int]:
        counts = {
            "airbox": int(np.count_nonzero(np.asarray(mesh.element_markers, dtype=np.int32) == 0)),
        }
        for entry in region_markers:
            geometry_name = entry.get("geometry_name")
            marker = entry.get("marker")
            if isinstance(geometry_name, str) and isinstance(marker, int):
                counts[geometry_name] = int(
                    np.count_nonzero(np.asarray(mesh.element_markers, dtype=np.int32) == marker)
                )
        return counts

    def _write_binary_cube_stl(self, path: Path) -> None:
        vertices = np.asarray(
            [
                [-1.0, -1.0, -1.0],
                [1.0, -1.0, -1.0],
                [1.0, 1.0, -1.0],
                [-1.0, 1.0, -1.0],
                [-1.0, -1.0, 1.0],
                [1.0, -1.0, 1.0],
                [1.0, 1.0, 1.0],
                [-1.0, 1.0, 1.0],
            ],
            dtype=np.float32,
        )
        faces = [
            (0, 1, 2), (0, 2, 3),
            (4, 6, 5), (4, 7, 6),
            (0, 4, 5), (0, 5, 1),
            (1, 5, 6), (1, 6, 2),
            (2, 6, 7), (2, 7, 3),
            (3, 7, 4), (3, 4, 0),
        ]
        with path.open("wb") as handle:
            header = b"fullmag cube".ljust(80, b"\0")
            handle.write(header)
            handle.write(struct.pack("<I", len(faces)))
            for i0, i1, i2 in faces:
                handle.write(struct.pack("<3f", 0.0, 0.0, 0.0))
                for index in (i0, i1, i2):
                    handle.write(struct.pack("<3f", *vertices[index]))
                handle.write(struct.pack("<H", 0))

    def _unit_tet_mesh(self) -> MeshData:
        return MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ]
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray([[0, 1, 2]], dtype=np.int32),
            boundary_markers=np.asarray([7], dtype=np.int32),
        )

    def _realize_two_nanoflower_shared_domain(
        self,
        *,
        airbox_hmax: float,
        default_hmax: float,
        left_hmax: float | None = None,
        right_hmax: float | None = None,
    ) -> tuple[MeshData, list[dict[str, object]]]:
        nanoflower = Path(__file__).resolve().parents[3] / "examples" / "nanoflower.stl"
        left = fm.ImportedGeometry(
            source=str(nanoflower),
            name="nanoflower_left_geom",
            units="nm",
        )
        right = fm.ImportedGeometry(
            source=str(nanoflower),
            name="nanoflower_right_geom",
            units="nm",
        ).translate((800e-9, 0.0, 0.0))

        per_geometry: list[dict[str, object]] = []
        if left_hmax is not None:
            per_geometry.append(
                {
                    "geometry": left.geometry_name,
                    "mode": "custom",
                    "hmax": f"{left_hmax:.12g}",
                }
            )
        if right_hmax is not None:
            per_geometry.append(
                {
                    "geometry": right.geometry_name,
                    "mode": "custom",
                    "hmax": f"{right_hmax:.12g}",
                }
            )

        return realize_fem_domain_mesh_asset(
            [left, right],
            fm.FEM(order=1, hmax=default_hmax),
            study_universe={
                "mode": "manual",
                "size": [1.6e-6, 8.0e-7, 6.0e-7],
                "center": [250e-9, 0.0, 0.0],
                "airbox_hmax": airbox_hmax,
            },
            mesh_workflow={
                "mesh_options": {
                    "algorithm_2d": 6,
                    "algorithm_3d": ALGO_3D_HXT,
                    "size_factor": 1.0,
                    "size_from_curvature": 0,
                    "smoothing_steps": 1,
                    "optimize_iterations": 1,
                    "narrow_regions": 0,
                    "compute_quality": False,
                    "per_element_quality": False,
                },
                "per_geometry": per_geometry,
            },
        )

    def test_meshdata_roundtrip_npz(self) -> None:
        base_mesh = self._unit_tet_mesh()
        mesh = MeshData.from_legacy_tet4(
            nodes=base_mesh.nodes,
            elements=base_mesh.elements,
            element_markers=base_mesh.element_markers,
            boundary_faces=base_mesh.boundary_faces,
            boundary_markers=base_mesh.boundary_markers,
            periodic_boundary_pairs=[
                {
                    "pair_id": "x_faces",
                    "marker_a": 21,
                    "marker_b": 22,
                    "translation": [1.0, 0.0, 0.0],
                }
            ],
            periodic_node_pairs=[
                {
                    "pair_id": "x_faces",
                    "node_a": 0,
                    "node_b": 1,
                }
            ],
        )

        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "mesh.npz"
            mesh.save(path)
            loaded = MeshData.load(path)

        np.testing.assert_allclose(mesh.nodes, loaded.nodes)
        np.testing.assert_array_equal(mesh.elements, loaded.elements)
        np.testing.assert_array_equal(mesh.element_markers, loaded.element_markers)
        np.testing.assert_array_equal(mesh.boundary_faces, loaded.boundary_faces)
        np.testing.assert_array_equal(mesh.boundary_markers, loaded.boundary_markers)
        self.assertEqual(loaded.periodic_boundary_pairs, mesh.periodic_boundary_pairs)
        self.assertEqual(loaded.periodic_node_pairs, mesh.periodic_node_pairs)

    def test_meshdata_loads_legacy_npz_without_periodic_metadata(self) -> None:
        mesh = self._unit_tet_mesh()

        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "legacy_mesh.npz"
            np.savez_compressed(
                path,
                nodes=mesh.nodes,
                elements=mesh.elements,
                element_markers=mesh.element_markers,
                boundary_faces=mesh.boundary_faces,
                boundary_markers=mesh.boundary_markers,
            )
            loaded = MeshData.load(path)

        np.testing.assert_allclose(mesh.nodes, loaded.nodes)
        np.testing.assert_array_equal(mesh.elements, loaded.elements)
        self.assertEqual(loaded.periodic_boundary_pairs, [])
        self.assertEqual(loaded.periodic_node_pairs, [])

    def test_study_universe_airbox_hmax_overrides_grading(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        airbox = _study_universe_airbox_options(
            [left],
            {
                "mode": "manual",
                "size": [8.0, 8.0, 8.0],
                "center": [0.0, 0.0, 0.0],
                "airbox_hmax": 0.5,
            },
        )
        self.assertIsNotNone(airbox)
        assert airbox is not None
        self.assertEqual(airbox.size, (8.0, 8.0, 8.0))
        self.assertEqual(airbox.center, (0.0, 0.0, 0.0))
        self.assertEqual(airbox.maximum_element_size, 0.5)

    def test_study_universe_auto_mode_accepts_explicit_size_as_airbox(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        airbox = _study_universe_airbox_options(
            [left],
            {
                "mode": "auto",
                "size": [10.0, 12.0, 14.0],
                "center": [1.0, -2.0, 3.0],
                "padding": [0.0, 0.0, 0.0],
                "airbox_hmax": 0.75,
            },
        )
        self.assertIsNotNone(airbox)
        assert airbox is not None
        self.assertEqual(airbox.size, (10.0, 12.0, 14.0))
        self.assertEqual(airbox.center, (1.0, -2.0, 3.0))
        self.assertEqual(airbox.maximum_element_size, 0.75)

    def test_study_universe_explicit_airbox_must_contain_geometry_bounds(self) -> None:
        waveguide = fm.ArchWaveguide(
            length=4.0,
            width=1.0,
            height=0.1,
            arch_height=0.0,
            name="waveguide",
        )

        with self.assertRaisesRegex(ValueError, "does not contain geometry bounds.*axis y"):
            _study_universe_airbox_options(
                [waveguide],
                {
                    "mode": "auto",
                    "size": [4.0, 0.2, 1.0],
                    "center": [0.0, 0.0, 0.0],
                },
            )

    def test_flat_arch_waveguide_occ_uses_box_not_loft(self) -> None:
        class _FakeOcc:
            def __init__(self) -> None:
                self.box_args: tuple[float, ...] | None = None

            def addBox(self, *args: float) -> int:
                self.box_args = tuple(float(arg) for arg in args)
                return 17

            def addThruSections(self, *_args: object, **_kwargs: object) -> list[tuple[int, int]]:
                raise AssertionError("flat ArchWaveguide must not use lofted thru-sections")

        fake_occ = _FakeOcc()
        fake_gmsh = SimpleNamespace(model=SimpleNamespace(occ=fake_occ))

        result = add_arch_waveguide_to_occ(
            fake_gmsh,
            fm.ArchWaveguide(
                length=4.0,
                width=1.0,
                height=0.1,
                arch_height=0.0,
                z0=0.2,
                name="flat",
            ),
        )

        self.assertEqual(result, [(3, 17)])
        assert fake_occ.box_args is not None
        np.testing.assert_allclose(
            fake_occ.box_args,
            (-2.0, -0.5, 0.15, 4.0, 1.0, 0.1),
        )

    def test_occ_airbox_interface_transition_uses_full_airbox_distance_with_hmin(self) -> None:
        self.assertEqual(
            _airbox_interface_dist_max(
                default_h_inner=0.150,
                h_inner=0.008,
                fallback_dist_max=0.500,
            ),
            0.500,
        )
        self.assertEqual(
            _airbox_interface_dist_max(
                default_h_inner=0.150,
                h_inner=0.008,
                fallback_dist_max=0.500,
            ),
            0.500,
        )

    def test_airbox_boundary_distance_uses_farthest_corner(self) -> None:
        distance = _airbox_boundary_distance_from_bbox(
            object_bounds_min=(-1.0, -1.0, -1.0),
            object_bounds_max=(1.0, 1.0, 1.0),
            airbox_bounds_min=(-4.0, -4.0, -4.0),
            airbox_bounds_max=(4.0, 4.0, 4.0),
        )

        self.assertAlmostEqual(distance, np.sqrt(27.0))
        self.assertGreater(distance, 3.0)

    def test_csg_sanitizer_checks_all_geometries_for_lofted_arch_waveguide(self) -> None:
        box = fm.Box(20e-9, 10e-9, 2e-9, name="box")
        arch = fm.ArchWaveguide(
            length=100e-9,
            width=40e-9,
            height=2e-9,
            arch_height=12e-9,
            name="arch",
        )
        resolved = _sanitize_csg_mesh_options_for_geometries(
            MeshOptions(algorithm_3d=ALGO_3D_DELAUNAY),
            [box, arch],
            context="test shared-domain OCC mesh",
        )

        self.assertEqual(resolved.algorithm_3d, ALGO_3D_HXT)

    def test_airbox_boundary_distance_is_zero_when_boxes_match(self) -> None:
        distance = _airbox_boundary_distance_from_bbox(
            object_bounds_min=(-1.0, -2.0, -3.0),
            object_bounds_max=(1.0, 2.0, 3.0),
            airbox_bounds_min=(-1.0, -2.0, -3.0),
            airbox_bounds_max=(1.0, 2.0, 3.0),
        )

        self.assertEqual(distance, 0.0)

    def test_airbox_boundary_distance_handles_asymmetric_padding(self) -> None:
        distance = _airbox_boundary_distance_from_bbox(
            object_bounds_min=(0.0, 0.0, 0.0),
            object_bounds_max=(1.0, 1.0, 1.0),
            airbox_bounds_min=(-1.0, -2.0, -3.0),
            airbox_bounds_max=(2.0, 3.0, 5.0),
        )

        self.assertAlmostEqual(distance, np.sqrt(21.0))

    def test_airbox_grading_field_honors_geometric_vs_linear(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

        geometric_fields = _FakeFieldApi()
        geometric_gmsh = type(
            "FakeGmsh",
            (),
            {
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": geometric_fields})()},
                )(),
            },
        )()
        geometric_id = _add_airbox_grading_field(
            geometric_gmsh,
            surface_tags=[11, 12],
            h_inner=0.002,
            h_outer=0.5,
            grading_ratio=1.3,
            grading_mode="geometric",
            dist_max=2.0,
        )

        self.assertIsNotNone(geometric_id)
        self.assertEqual(
            list(geometric_fields.kinds.values()),
            ["Distance", "MathEval", "MathEval", "Min"],
        )
        geometric_expr = geometric_fields.strings[(2, "F")]
        self.assertIn("exp(", geometric_expr)
        self.assertIn("log(0.5 / 0.002)", geometric_expr)
        self.assertIn("F1 / 2", geometric_expr)

        linear_fields = _FakeFieldApi()
        linear_gmsh = type(
            "FakeGmsh",
            (),
            {
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": linear_fields})()},
                )(),
            },
        )()
        linear_id = _add_airbox_grading_field(
            linear_gmsh,
            surface_tags=[11, 12],
            h_inner=0.002,
            h_outer=0.5,
            grading_ratio=1.3,
            grading_mode="linear",
            dist_max=2.0,
        )

        self.assertIsNotNone(linear_id)
        self.assertEqual(list(linear_fields.kinds.values()), ["Distance", "Threshold"])
        self.assertAlmostEqual(linear_fields.numbers[(2, "DistMax")], 2.0)

    def test_airbox_grading_field_is_restricted_to_air_volumes(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

        fields = _FakeFieldApi()
        gmsh = type(
            "FakeGmsh",
            (),
            {
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": fields})()},
                )(),
            },
        )()

        field_id = _add_airbox_grading_field(
            gmsh,
            surface_tags=[11, 12],
            h_inner=0.002,
            h_outer=0.5,
            grading_ratio=1.3,
            grading_mode="geometric",
            dist_max=2.0,
            air_volume_tags=[101, 102],
        )

        self.assertEqual(field_id, 5)
        self.assertEqual(
            list(fields.kinds.values()),
            ["Distance", "MathEval", "MathEval", "Min", "Restrict"],
        )
        self.assertEqual(fields.numbers[(5, "InField")], 4.0)
        self.assertEqual(fields.numbers[(5, "VolumesList")], [101.0, 102.0])

    def test_airbox_geometric_grading_adds_rectangular_boundary_envelope(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

        fields = _FakeFieldApi()
        gmsh = type(
            "FakeGmsh",
            (),
            {
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": fields})()},
                )(),
            },
        )()

        field_id = _add_airbox_grading_field(
            gmsh,
            surface_tags=[11],
            h_inner=0.002,
            h_outer=0.5,
            grading_ratio=1.5,
            grading_mode="geometric",
            dist_max=2.0,
            object_bounds_min=(-1.0, -0.5, -0.1),
            object_bounds_max=(1.0, 0.5, 0.1),
            airbox_bounds_min=(-4.0, -3.0, -2.0),
            airbox_bounds_max=(4.0, 3.0, 2.0),
        )

        self.assertIsNotNone(field_id)
        self.assertEqual(
            list(fields.kinds.values()),
            ["Distance", "MathEval", "MathEval", "Min", "MathEval", "Max"],
        )
        envelope_expr = fields.strings[(5, "F")]
        self.assertIn("exp(", envelope_expr)
        self.assertIn("log(0.5 /", envelope_expr)
        self.assertIn("x", envelope_expr)
        self.assertIn("y", envelope_expr)
        self.assertIn("z", envelope_expr)
        self.assertIn("0.5", envelope_expr)
        self.assertNotIn("Sqrt(", envelope_expr)

    def test_airbox_grading_uses_radial_envelope_for_sphere(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

        fields = _FakeFieldApi()
        gmsh = type(
            "FakeGmsh",
            (),
            {
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": fields})()},
                )(),
            },
        )()

        field_id = _add_airbox_grading_field(
            gmsh,
            surface_tags=[11],
            h_inner=0.002,
            h_outer=0.5,
            grading_ratio=1.5,
            grading_mode="geometric",
            dist_max=2.0,
            airbox_shape="sphere",
            airbox_center=(0.0, 0.0, 0.0),
            object_radius=1.0,
            airbox_radius=4.0,
        )

        self.assertIsNotNone(field_id)
        self.assertEqual(
            list(fields.kinds.values()),
            ["Distance", "MathEval", "MathEval", "Min", "MathEval", "Max"],
        )
        envelope_expr = fields.strings[(5, "F")]
        self.assertIn("Sqrt((x - (0))", envelope_expr)
        self.assertIn(" / 3", envelope_expr)
        self.assertNotIn("Max(Max(Max(", envelope_expr)

    def test_study_universe_airbox_growth_and_grading_propagate(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        airbox = _study_universe_airbox_options(
            [left],
            {
                "mode": "manual",
                "size": [8.0, 8.0, 8.0],
                "center": [0.0, 0.0, 0.0],
                "airbox_hmax": 0.5,
                "airbox_hmin": 0.2,
                "airbox_growth_rate": 1.45,
                "airbox_grading": "linear",
            },
        )
        self.assertIsNotNone(airbox)
        assert airbox is not None
        self.assertEqual(airbox.maximum_element_size, 0.5)
        self.assertEqual(airbox.minimum_element_size, 0.2)
        self.assertEqual(airbox.grading_ratio, 1.45)
        self.assertEqual(airbox.grading_mode, "linear")

    def test_study_universe_airbox_grading_auto_resolves_to_geometric(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        airbox = _study_universe_airbox_options(
            [left],
            {
                "mode": "manual",
                "size": [8.0, 8.0, 8.0],
                "airbox_growth_rate": 1.25,
                "airbox_grading": "auto",
            },
        )
        self.assertIsNotNone(airbox)
        assert airbox is not None
        self.assertEqual(airbox.grading_ratio, 1.25)
        self.assertEqual(airbox.grading_mode, "geometric")

    def test_meshdata_roundtrip_json(self) -> None:
        mesh = self._unit_tet_mesh()

        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "mesh.json"
            mesh.save(path)
            loaded = MeshData.load(path)

        np.testing.assert_allclose(mesh.nodes, loaded.nodes)
        np.testing.assert_array_equal(mesh.elements, loaded.elements)
        np.testing.assert_array_equal(mesh.element_markers, loaded.element_markers)
        np.testing.assert_array_equal(mesh.boundary_faces, loaded.boundary_faces)
        np.testing.assert_array_equal(mesh.boundary_markers, loaded.boundary_markers)

    def test_meshdata_to_ir_includes_mesh_statistics(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=self._unit_tet_mesh().nodes,
            elements=self._unit_tet_mesh().elements,
            element_markers=np.asarray([0], dtype=np.int32),
            boundary_faces=self._unit_tet_mesh().boundary_faces,
            boundary_markers=self._unit_tet_mesh().boundary_markers,
            quality=MeshQualityReport(
                n_elements=1,
                sicn_min=0.5,
                sicn_max=0.5,
                sicn_mean=0.5,
                sicn_p5=0.5,
                sicn_histogram=[0] * 20,
                gamma_min=0.25,
                gamma_mean=0.25,
                gamma_histogram=[0] * 20,
                volume_min=1.0 / 6.0,
                volume_max=1.0 / 6.0,
                volume_mean=1.0 / 6.0,
                volume_std=0.0,
                avg_quality=0.5,
                element_gamma=[0.25],
            ),
            per_domain_quality={
                0: MeshQualityReport(
                    n_elements=1,
                    sicn_min=0.5,
                    sicn_max=0.5,
                    sicn_mean=0.5,
                    sicn_p5=0.5,
                    sicn_histogram=[0] * 20,
                    gamma_min=0.25,
                    gamma_mean=0.25,
                    gamma_histogram=[0] * 20,
                    volume_min=1.0 / 6.0,
                    volume_max=1.0 / 6.0,
                    volume_mean=1.0 / 6.0,
                    volume_std=0.0,
                    avg_quality=0.5,
                )
            },
        )

        stats = mesh.to_ir("unit")["mesh_statistics"]

        self.assertEqual(stats["mesh_name"], "unit")
        self.assertEqual(stats["global"]["element_count"], 1)
        self.assertEqual(stats["scopes"][0]["role"], "air")
        self.assertEqual(stats["scopes"][0]["label"], "Airbox")
        self.assertAlmostEqual(stats["global"]["volume"]["ratio"], 1.0)
        self.assertAlmostEqual(stats["global"]["edge_length"]["min"], 1.0)
        self.assertAlmostEqual(stats["global"]["edge_length"]["max"], np.sqrt(2.0))
        self.assertAlmostEqual(
            stats["global"]["edge_length"]["mean"],
            (1.0 + np.sqrt(2.0)) / 2.0,
        )
        characteristic_size = (6.0 * np.sqrt(2.0) / 6.0) ** (1.0 / 3.0)
        self.assertAlmostEqual(
            stats["global"]["characteristic_size"]["min"],
            characteristic_size,
        )
        self.assertAlmostEqual(
            stats["global"]["characteristic_size"]["max"],
            characteristic_size,
        )
        self.assertEqual(
            stats["global"]["characteristic_size"]["histogram"],
            [
                {
                    "lo": characteristic_size,
                    "hi": characteristic_size,
                    "count": 1,
                }
            ],
        )
        self.assertEqual(
            {
                "global_elements": stats["global"]["element_count"],
                "airbox_elements": stats["scopes"][0]["element_count"],
                "worst_element_count": len(stats["worst_elements"]),
                "worst_element_marker": stats["worst_elements"][0]["marker"],
                "worst_element_gamma": stats["worst_elements"][0]["gamma"],
            },
            {
                "global_elements": 1,
                "airbox_elements": 1,
                "worst_element_count": 1,
                "worst_element_marker": 0,
                "worst_element_gamma": 0.25,
            },
        )

    def test_meshdata_to_ir_reports_thirty_characteristic_size_bins(self) -> None:
        scales = np.asarray([1.0, 1.5, 2.0, 3.0, 5.0, 8.0], dtype=np.float64)
        nodes: list[list[float]] = []
        elements: list[list[int]] = []
        for index, scale in enumerate(scales):
            base = len(nodes)
            offset = float(index) * 20.0
            nodes.extend(
                [
                    [offset, 0.0, 0.0],
                    [offset + float(scale), 0.0, 0.0],
                    [offset, float(scale), 0.0],
                    [offset, 0.0, float(scale)],
                ]
            )
            elements.append([base, base + 1, base + 2, base + 3])

        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(nodes, dtype=np.float64),
            elements=np.asarray(elements, dtype=np.int32),
            element_markers=np.zeros(len(elements), dtype=np.int32),
            boundary_faces=np.empty((0, 3), dtype=np.int32),
            boundary_markers=np.empty((0,), dtype=np.int32),
        )

        stats = mesh.to_ir("scaled")["mesh_statistics"]
        bins = stats["global"]["characteristic_size"]["histogram"]

        self.assertEqual(len(bins), 30)
        self.assertEqual(sum(bin_["count"] for bin_ in bins), len(elements))

    def test_mesh_statistics_reports_per_marker_boundary_faces(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 1.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3], [1, 2, 3, 4]], dtype=np.int32),
            element_markers=np.asarray([1, 2], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 4],
                    [1, 3, 4],
                    [2, 3, 4],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 20, 20, 20], dtype=np.int32),
        )

        stats = mesh.to_ir("shared_domain")["mesh_statistics"]
        scopes = {
            scope["marker"]: scope
            for scope in stats["scopes"]
            if scope.get("marker") is not None
        }
        boundary_scopes = {scope["id"]: scope for scope in stats["scopes"]}

        self.assertEqual(scopes[1]["boundary_face_count"], 3)
        self.assertEqual(scopes[2]["boundary_face_count"], 3)
        self.assertEqual(boundary_scopes["boundary:gamma_out"]["boundary_face_count"], 6)
        self.assertEqual(
            boundary_scopes["boundary:mag_air_interface"]["boundary_face_count"],
            1,
        )

    def test_periodic_shared_domain_uses_airbox_outer_surfaces(self) -> None:
        self.assertEqual(
            _periodic_candidate_surface_tags(
                gamma_out=[42, 7],
                component_surface_tags={"film": [1, 2, 3]},
                has_airbox=True,
            ),
            [7, 42],
        )
        self.assertEqual(
            _periodic_candidate_surface_tags(
                gamma_out=[42, 7],
                component_surface_tags={"film": [1, 2, 3]},
                has_airbox=True,
                all_surface_tags=[9, 2, 9],
            ),
            [2, 9],
        )
        self.assertEqual(
            _periodic_candidate_surface_tags(
                gamma_out=[],
                component_surface_tags={"left": [3, 1], "right": [2, 3]},
                has_airbox=False,
            ),
            [1, 2, 3],
        )

    def test_periodic_surface_matching_tolerates_occ_bbox_fuzz(self) -> None:
        class _FakeMesh:
            def __init__(self) -> None:
                self.calls: list[tuple[list[int], list[int], list[float]]] = []

            def setPeriodic(
                self,
                dim: int,
                slave_tags: list[int],
                master_tags: list[int],
                affine: list[float],
            ) -> None:
                self.calls.append((slave_tags, master_tags, affine))

        class _FakeModel:
            def __init__(self) -> None:
                self.mesh = _FakeMesh()
                self.bounds = {
                    1: (-0.04000004, -0.04000000, -0.005, -0.03999996, 0.04000000, 0.005),
                    2: (0.03999996, -0.04000000, -0.005, 0.04000004, 0.04000000, 0.005),
                    3: (-0.04000000, -0.04000004, -0.005, 0.04000000, -0.03999996, 0.005),
                    4: (-0.04000000, 0.03999996, -0.005, 0.04000000, 0.04000004, 0.005),
            }

            def getBoundingBox(self, dim: int, tag: int) -> tuple[float, ...]:
                assert dim == 2
                return self.bounds[tag]

        class _FakeGmsh:
            def __init__(self) -> None:
                self.model = _FakeModel()

        gmsh = _FakeGmsh()

        specs = _configure_axis_periodic_surfaces(
            gmsh,
            surface_tags=[1, 2, 3, 4],
            pair_ids=["x_faces"],
        )

        self.assertEqual(len(specs), 1)
        self.assertEqual(specs[0]["pair_id"], "x_faces")
        self.assertEqual(specs[0]["master_tag"], 1)
        self.assertEqual(specs[0]["slave_tag"], 2)
        self.assertEqual(specs[0]["axis_hint"], "x")
        self.assertEqual(gmsh.model.mesh.calls[0][0], [2])
        self.assertEqual(gmsh.model.mesh.calls[0][1], [1])

    def test_periodic_boundary_surfaces_get_non_robin_physical_markers(self) -> None:
        class _FakeModel:
            def __init__(self) -> None:
                self.physical_groups: list[tuple[int, list[int], int]] = []
                self.names: list[tuple[int, int, str]] = []

            def addPhysicalGroup(self, dim: int, tags: list[int], tag: int) -> None:
                self.physical_groups.append((dim, list(tags), tag))

            def setPhysicalName(self, dim: int, tag: int, name: str) -> None:
                self.names.append((dim, tag, name))

        class _FakeGmsh:
            def __init__(self) -> None:
                self.model = _FakeModel()

        specs = [
            {
                "pair_id": "x_faces",
                "master_tag": 14,
                "slave_tag": 18,
                "marker_a": 14,
                "marker_b": 18,
            },
            {
                "pair_id": "y_faces",
                "master_tag": 15,
                "slave_tag": 16,
                "marker_a": 15,
                "marker_b": 16,
            },
        ]
        gmsh = _FakeGmsh()

        surfaces = _add_periodic_boundary_physical_groups(
            gmsh,
            specs,
            reserved_markers={10, 99},
        )

        self.assertEqual(surfaces, {14, 15, 16, 18})
        markers = [group[2] for group in gmsh.model.physical_groups]
        self.assertEqual(markers, [100, 101, 102, 103])
        self.assertNotIn(99, markers)
        self.assertNotIn(10, markers)
        self.assertEqual(specs[0]["marker_a"], 100)
        self.assertEqual(specs[0]["marker_b"], 101)
        self.assertEqual(specs[1]["marker_a"], 102)
        self.assertEqual(specs[1]["marker_b"], 103)

    def test_extract_periodic_pairs_preserves_multiple_marker_pairs_per_axis(self) -> None:
        class _FakeMesh:
            def getPeriodicNodes(self, dim: int, slave_tag: int):
                assert dim == 2
                data = {
                    # Deliberately return the pairs out of node order.  The
                    # Gmsh API does not promise an ordering across processes.
                    18: (14, [181, 180], [141, 140], []),
                    20: (16, [201, 200], [161, 160], []),
                }
                return data[slave_tag]

        class _FakeModel:
            def __init__(self) -> None:
                self.mesh = _FakeMesh()

        class _FakeGmsh:
            def __init__(self) -> None:
                self.model = _FakeModel()

        node_index = {
            140: 0,
            141: 1,
            160: 2,
            161: 3,
            180: 4,
            181: 5,
            200: 6,
            201: 7,
        }
        specs = [
            {
                "pair_id": "x_faces",
                "master_tag": 14,
                "slave_tag": 18,
                "marker_a": 100,
                "marker_b": 101,
                "translation": [200e-9, 0.0, 0.0],
                "tolerance_m": 1.0e-12,
            },
            {
                "pair_id": "x_faces",
                "master_tag": 16,
                "slave_tag": 20,
                "marker_a": 102,
                "marker_b": 103,
                "translation": [200e-9, 0.0, 0.0],
                "tolerance_m": 1.0e-12,
            },
        ]

        boundary_pairs, node_pairs = _extract_periodic_pairs(_FakeGmsh(), node_index, specs)

        self.assertEqual(
            [(pair["pair_id"], pair["marker_a"], pair["marker_b"]) for pair in boundary_pairs],
            [("x_faces", 100, 101), ("x_faces", 102, 103)],
        )
        self.assertEqual(
            [(pair["pair_id"], pair["node_a"], pair["node_b"]) for pair in node_pairs],
            [
                ("x_faces", 0, 4),
                ("x_faces", 1, 5),
                ("x_faces", 2, 6),
                ("x_faces", 3, 7),
            ],
        )

    def test_quality_arrays_reorder_to_mesh_element_tags(self) -> None:
        quality = MeshQualityReport(
            n_elements=2,
            sicn_min=0.1,
            sicn_max=0.8,
            sicn_mean=0.45,
            sicn_p5=0.135,
            sicn_histogram=[0] * 20,
            gamma_min=0.2,
            gamma_mean=0.55,
            gamma_histogram=[0] * 20,
            volume_min=1.0,
            volume_max=2.0,
            volume_mean=1.5,
            volume_std=0.5,
            avg_quality=0.45,
            element_sicn=[0.1, 0.8],
            element_gamma=[0.2, 0.9],
            element_volume=[1.0, 2.0],
            element_tags=[20, 10],
        )

        reordered = _align_quality_report_to_element_tags(quality, [10, 20])

        self.assertIsNotNone(reordered)
        self.assertEqual(reordered.element_tags, [10, 20])
        self.assertEqual(reordered.element_sicn, [0.8, 0.1])
        self.assertEqual(reordered.element_gamma, [0.9, 0.2])
        self.assertEqual(reordered.element_volume, [2.0, 1.0])

    def test_per_domain_quality_uses_final_shared_domain_markers(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [2.0, 0.0, 0.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3], [1, 4, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([0, 1], dtype=np.int32),
            boundary_faces=np.zeros((0, 3), dtype=np.int32),
            boundary_markers=np.zeros(0, dtype=np.int32),
            quality=MeshQualityReport(
                n_elements=2,
                sicn_min=0.2,
                sicn_max=0.7,
                sicn_mean=0.45,
                sicn_p5=0.225,
                sicn_histogram=[0] * 20,
                gamma_min=0.3,
                gamma_mean=0.55,
                gamma_histogram=[0] * 20,
                volume_min=1.0,
                volume_max=2.0,
                volume_mean=1.5,
                volume_std=0.5,
                avg_quality=0.45,
                element_sicn=[0.2, 0.7],
                element_gamma=[0.3, 0.8],
                element_volume=[1.0, 2.0],
                element_tags=[1, 2],
            ),
        )
        final_markers = np.asarray([1, 0], dtype=np.int32)

        per_domain = build_per_domain_quality_from_mesh_arrays(
            mesh.nodes,
            mesh.elements,
            final_markers,
            mesh.quality,
        )

        self.assertIsNotNone(per_domain)
        self.assertEqual(set(per_domain.keys()), {0, 1})
        self.assertAlmostEqual(per_domain[0].gamma_min, 0.8)
        self.assertAlmostEqual(per_domain[1].gamma_min, 0.3)
        self.assertEqual(per_domain[0].n_elements, 1)
        self.assertEqual(per_domain[1].n_elements, 1)

    def test_mixed_per_domain_quality_rekeys_only_bijective_marker_changes(self) -> None:
        def report(sicn: float) -> MeshQualityReport:
            return MeshQualityReport(
                n_elements=1,
                sicn_min=sicn,
                sicn_max=sicn,
                sicn_mean=sicn,
                sicn_p5=sicn,
                sicn_histogram=[0] * 20,
                gamma_min=0.5,
                gamma_mean=0.5,
                gamma_histogram=[0] * 20,
                volume_min=1.0,
                volume_max=1.0,
                volume_mean=1.0,
                volume_std=0.0,
                avg_quality=sicn,
            )

        first = report(0.2)
        second = report(0.8)
        reports = {10: first, 20: second}

        rekeyed = mesh_asset_pipeline._rekey_per_domain_quality_for_markers(
            np.asarray([10, 20], dtype=np.int32),
            np.asarray([1, 2], dtype=np.int32),
            reports,
        )

        self.assertIsNotNone(rekeyed)
        assert rekeyed is not None
        self.assertIs(rekeyed[1], first)
        self.assertIs(rekeyed[2], second)
        self.assertIsNone(
            mesh_asset_pipeline._rekey_per_domain_quality_for_markers(
                np.asarray([10, 20], dtype=np.int32),
                np.asarray([1, 1], dtype=np.int32),
                reports,
            )
        )
        self.assertIsNone(
            mesh_asset_pipeline._rekey_per_domain_quality_for_markers(
                np.asarray([10, 10], dtype=np.int32),
                np.asarray([1, 2], dtype=np.int32),
                {10: report(0.2)},
            )
        )

        mixed_quality = MeshQualityReport(
            n_elements=4,
            sicn_min=0.6,
            sicn_max=0.9,
            sicn_mean=0.75,
            sicn_p5=0.63,
            sicn_histogram=[0] * 20,
            gamma_min=0.7,
            gamma_mean=0.7,
            gamma_histogram=[0] * 20,
            volume_min=1.0 / 6.0,
            volume_max=4.0 / 3.0,
            volume_mean=0.75,
            volume_std=0.0,
            avg_quality=0.75,
            element_sicn=[0.9, 0.8, 0.7, 0.6],
            element_volume=[1.0 / 6.0, 0.5, 4.0 / 3.0, 1.0],
            gamma_element_count=2,
        )
        mixed_mesh = self._regular_mixed_quality_statistics_mesh(
            quality=mixed_quality,
            per_domain_quality={
                0: report(-0.1),
                1: report(-0.2),
                2: report(-0.3),
                3: report(-0.4),
            },
        )
        reaggregated = mesh_asset_pipeline._quality_reports_for_final_mixed_markers(
            mixed_mesh,
            np.asarray([1, 1, 2, 2], dtype=np.int32),
        )
        self.assertIsNotNone(reaggregated)
        assert reaggregated is not None
        self.assertEqual(reaggregated[1].n_elements, 2)
        self.assertAlmostEqual(reaggregated[1].sicn_min, 0.8)
        self.assertAlmostEqual(reaggregated[1].sicn_mean, 0.85)
        self.assertEqual(
            reaggregated[1].quality_by_family["prism6"]["gamma"]["status"],
            "unavailable",
        )
    def test_mesh_statistics_publish_metric_ranked_worst_elements(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [2.0, 0.0, 0.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3], [1, 4, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1, 1], dtype=np.int32),
            boundary_faces=np.zeros((0, 3), dtype=np.int32),
            boundary_markers=np.zeros(0, dtype=np.int32),
            quality=MeshQualityReport(
                n_elements=2,
                sicn_min=0.05,
                sicn_max=0.8,
                sicn_mean=0.425,
                sicn_p5=0.0875,
                sicn_histogram=[0] * 20,
                gamma_min=0.04,
                gamma_mean=0.47,
                gamma_histogram=[0] * 20,
                volume_min=1.0,
                volume_max=2.0,
                volume_mean=1.5,
                volume_std=0.5,
                avg_quality=0.425,
                element_sicn=[0.8, 0.05],
                element_gamma=[0.04, 0.9],
                element_volume=[1.0, 2.0],
                element_tags=[1, 2],
            ),
        )

        payload = mesh.to_ir("ranked")["mesh_statistics"]

        self.assertEqual(payload["worst_elements"][0]["element_index"], 0)
        self.assertEqual(
            payload["worst_elements_by_metric"]["gamma"][0]["element_index"],
            0,
        )
        self.assertEqual(
            payload["worst_elements_by_metric"]["sicn"][0]["element_index"],
            1,
        )
        self.assertEqual(
            payload["worst_elements_by_metric"]["sicn"][0]["rank_metric"],
            "sicn",
        )
        self.assertEqual(payload["global"]["gamma"]["threshold"], 0.08)
        self.assertEqual(payload["global"]["gamma"]["below_threshold_count"], 1)
        self.assertEqual(payload["global"]["gamma"]["below_threshold_fraction"], 0.5)
        self.assertEqual(payload["global"]["sicn"]["threshold"], 0.1)
        self.assertEqual(payload["global"]["sicn"]["below_threshold_count"], 1)
        self.assertEqual(payload["global"]["sicn"]["below_threshold_fraction"], 0.5)

    def test_swept_quality_does_not_label_gamma_proxy_as_sicn(self) -> None:
        mesh = self._unit_tet_mesh()
        quality = _compute_swept_quality(mesh.nodes, mesh.elements)
        swept_mesh = MeshData.from_legacy_tet4(
            nodes=mesh.nodes,
            elements=mesh.elements,
            element_markers=mesh.element_markers,
            boundary_faces=mesh.boundary_faces,
            boundary_markers=mesh.boundary_markers,
            quality=quality,
        )

        stats = swept_mesh.to_ir("swept")["mesh_statistics"]

        self.assertEqual(quality.quality_source, "swept_topology_proxy")
        self.assertEqual(quality.sicn_histogram, [])
        self.assertIsNone(quality.element_sicn)
        self.assertEqual(stats["quality_source"], "swept_topology_proxy")
        self.assertIsNone(stats["global"]["sicn"])
        self.assertIsNotNone(stats["global"]["gamma"])

    def test_remesh_cli_payload_carries_build_truth_and_mesh_statistics(self) -> None:
        mesh = self._unit_tet_mesh()
        report = SharedDomainBuildReport(
            build_mode="component_aware",
            fallbacks_triggered=["swept_prism_fallback"],
            effective_airbox_target=ResolvedAirboxTarget(
                hmax=40e-9,
                hmin=4e-9,
                growth_rate=1.3,
            ),
            effective_per_object_targets={
                "free_layer": ResolvedSharedObjectTarget(
                    geometry_name="free_layer",
                    marker=1,
                    hmax=8e-9,
                    source="recipe_override",
                )
            },
            used_size_field_kinds=["Box"],
            operation_statuses=[
                MeshOperationStatus(
                    kind="swept_prism",
                    scope="free_layer",
                    requested=True,
                    status="fallback",
                    requested_method="swept_prism",
                    actual_method="free_tetrahedral",
                    reason="airbox combined-domain swept workflow is not implemented",
                )
            ],
            thin_film_diagnostics=[
                ThinFilmDiagnostic(
                    geometry_name="free_layer",
                    scope="free_layer",
                    is_thin_film=True,
                    thickness=9e-9,
                    lateral_size=100e-9,
                    aspect_ratio=11.1,
                    requested_layers=3,
                    estimated_layers_from_hmax=1,
                    hmax_to_thickness_ratio=0.89,
                    requested_method="swept_prism",
                    actual_method="free_tetrahedral",
                    warnings=["requested swept/prism meshing fell back to free tetrahedral"],
                )
            ],
        )
        report_payload = report.to_dict()

        payload = _mesh_result_payload(
            mesh,
            mesh_name="shared-domain",
            generation_mode="shared_domain_manual_remesh",
            mesh_provenance={
                "shared_domain_build_report": report_payload,
                "operation_statuses": report_payload["operation_statuses"],
                "thin_film_diagnostics": report_payload["thin_film_diagnostics"],
            },
        )

        self.assertEqual(payload["mesh_statistics"]["global"]["element_count"], 1)
        self.assertEqual(
            payload["mesh_provenance"]["operation_statuses"][0]["status"],
            "fallback",
        )
        self.assertEqual(
            payload["mesh_provenance"]["thin_film_diagnostics"][0]["actual_method"],
            "free_tetrahedral",
        )

    def test_remesh_cli_payload_writes_per_element_quality_artifact(self) -> None:
        unit = self._unit_tet_mesh()
        mesh = MeshData.from_legacy_tet4(
            nodes=unit.nodes,
            elements=unit.elements,
            element_markers=unit.element_markers,
            boundary_faces=unit.boundary_faces,
            boundary_markers=unit.boundary_markers,
            quality=MeshQualityReport(
                n_elements=1,
                sicn_min=0.5,
                sicn_max=0.5,
                sicn_mean=0.5,
                sicn_p5=0.5,
                sicn_histogram=[0] * 20,
                gamma_min=0.25,
                gamma_mean=0.25,
                gamma_histogram=[0] * 20,
                volume_min=1.0 / 6.0,
                volume_max=1.0 / 6.0,
                volume_mean=1.0 / 6.0,
                volume_std=0.0,
                avg_quality=0.5,
                element_sicn=[0.5],
                element_gamma=[0.25],
                element_volume=[1.0 / 6.0],
            ),
        )

        with tempfile.TemporaryDirectory() as tmp_dir:
            payload = _mesh_result_payload(
                mesh,
                mesh_name="shared-domain",
                generation_mode="shared_domain_manual_remesh",
                mesh_provenance={},
                topology_artifact_dir=tmp_dir,
            )

            artifact = payload["quality_data_artifact"]
            artifact_path = Path(artifact["path"])
            data = artifact_path.read_bytes()

        self.assertEqual(artifact["kind"], "fmmq.v1")
        self.assertEqual(artifact["element_count"], 1)
        self.assertEqual(artifact["metrics"], ["sicn", "gamma", "volume"])
        self.assertEqual(data[:4], b"FMMQ")
        self.assertEqual(data[4], 1)
        self.assertEqual(data[5], 1)
        self.assertEqual(struct.unpack_from("<I", data, 8)[0], 1)
        self.assertEqual(struct.unpack_from("<I", data, 12)[0], 0b111)
        self.assertAlmostEqual(struct.unpack_from("<d", data, 32)[0], 0.5)
        self.assertAlmostEqual(struct.unpack_from("<d", data, 40)[0], 0.25)
        self.assertAlmostEqual(struct.unpack_from("<d", data, 48)[0], 1.0 / 6.0)

    def test_fmmq_v2_artifact_path_is_scoped_to_canonical_identity(self) -> None:
        mesh = self._unit_tet_mesh()

        with tempfile.TemporaryDirectory() as tmp_dir:
            first = _write_quality_data_artifact_v2_if_available(
                mesh,
                mesh_name="shared-domain",
                mesh_provenance={
                    "policy_fingerprint": "sha256:policy-one",
                    "mesh_revision": "revision-one",
                },
                quality_artifact_dir=tmp_dir,
            )
            second = _write_quality_data_artifact_v2_if_available(
                mesh,
                mesh_name="shared-domain",
                mesh_provenance={
                    "policy_fingerprint": "sha256:policy-two",
                    "mesh_revision": "revision-two",
                },
                quality_artifact_dir=tmp_dir,
            )

            self.assertIsNotNone(first)
            self.assertIsNotNone(second)
            first_path = Path(first["path"])
            second_path = Path(second["path"])
            self.assertNotEqual(first_path, second_path)
            self.assertTrue(first_path.is_file())
            self.assertTrue(second_path.is_file())
            self.assertRegex(first_path.name, r"-quality-v2-[0-9a-f]{64}\.fmmq$")
            self.assertRegex(second_path.name, r"-quality-v2-[0-9a-f]{64}\.fmmq$")

    def test_shared_domain_report_includes_truth_first_operation_statuses(self) -> None:
        geometry = fm.Cylinder(radius=50e-9, height=9e-9, name="free_layer")
        mesh_options = MeshOptions(
            algorithm_3d=ALGO_3D_MMG3D,
            size_fields=[{"kind": "Box", "params": {"VIn": 8e-9}}],
            smoothing_steps=0,
            optimize=None,
            optimize_iters=3,
            mesh_strategy="swept_prism",
            through_thickness_elements=3,
        )

        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=AirboxOptions(maximum_element_size=100e-9),
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=list(mesh_options.size_fields),
            region_markers=[{"geometry_name": "free_layer", "marker": 1}],
            build_mode="single_geometry_occ",
            fallbacks_triggered=[],
            mesh_options=mesh_options,
        )
        payload = report.to_dict()
        statuses = {
            (entry["kind"], entry["scope"]): entry
            for entry in payload["operation_statuses"]  # type: ignore[index]
        }

        self.assertEqual(statuses[("optimizer", "global")]["status"], "skipped")
        self.assertEqual(statuses[("optimizer", "global")]["details"]["optimize_iters"], 3)
        self.assertEqual(statuses[("algorithm_3d", "global")]["status"], "fallback")
        self.assertEqual(statuses[("algorithm_3d", "global")]["requested_method"], "MMG3D")
        self.assertEqual(statuses[("algorithm_3d", "global")]["actual_method"], "HXT")
        self.assertEqual(statuses[("swept_prism", "free_layer")]["status"], "fallback")
        self.assertIn("airbox", statuses[("swept_prism", "free_layer")]["reason"])
        self.assertEqual(
            payload["region_markers"],
            [{"geometry_name": "free_layer", "marker": 1}],
        )
        realized_fields = payload["size_fields_realized"]  # type: ignore[index]
        self.assertEqual(realized_fields[0]["id"], "sf1")
        self.assertEqual(realized_fields[0]["kind"], "Box")
        self.assertEqual(realized_fields[0]["status"], "requested")
        self.assertEqual(realized_fields[0]["source"], "scene_config")

        diagnostics = payload["thin_film_diagnostics"]  # type: ignore[index]
        self.assertEqual(len(diagnostics), 1)
        diagnostic = diagnostics[0]
        self.assertEqual(diagnostic["geometry_name"], "free_layer")
        self.assertTrue(diagnostic["is_thin_film"])
        self.assertEqual(diagnostic["requested_layers"], 3)
        self.assertEqual(diagnostic["estimated_layers_from_maximum_element_size"], 1)
        self.assertEqual(diagnostic["actual_method"], "free_tetrahedral")
        warning_text = "\n".join(diagnostic["warnings"])
        self.assertIn("below 4", warning_text)
        self.assertIn("smoothing is disabled", warning_text)
        self.assertIn("fell back", warning_text)

    def test_shared_domain_report_marks_arch_waveguide_swept_downgrade(self) -> None:
        geometry = fm.ArchWaveguide(
            length=100e-9,
            width=40e-9,
            height=5e-9,
            arch_height=20e-9,
            name="arch_waveguide",
        )
        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=None,
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "arch_waveguide", "marker": 1}],
            build_mode="component_aware",
            fallbacks_triggered=[],
            mesh_options=MeshOptions(
                mesh_strategy="swept_prism",
                through_thickness_elements=3,
            ),
        )

        statuses = {
            (status.kind, status.scope): status
            for status in report.operation_statuses
        }
        swept = statuses[("swept_prism", "arch_waveguide")]
        self.assertTrue(report.degraded)
        self.assertEqual(swept.status, "fallback")
        self.assertEqual(swept.actual_method, "free_tetrahedral")
        self.assertIn("prism6 topology is not preserved", swept.reason or "")
        self.assertEqual(report.thin_film_diagnostics[0].actual_method, "free_tetrahedral")
        self.assertIn(
            "requested swept/prism meshing fell back to free tetrahedral",
            report.thin_film_diagnostics[0].warnings,
        )

    def test_effective_algorithm_accounts_for_generated_and_preexisting_fields(self) -> None:
        generated = MeshOptions(
            algorithm_3d=ALGO_3D_MMG3D,
            size_preset="fine",
        )
        effective, reason = resolve_effective_algorithm_3d(generated)
        self.assertEqual(effective, ALGO_3D_HXT)
        self.assertIsNotNone(reason)
        self.assertIn("curvature refinement", reason or "")

        explicit = MeshOptions(algorithm_3d=ALGO_3D_MMG3D)
        effective, reason = resolve_effective_algorithm_3d(
            explicit,
            preexisting_field_ids=[17],
        )
        self.assertEqual(effective, ALGO_3D_HXT)
        self.assertIn("pre-existing background fields", reason or "")

        report = _build_shared_domain_build_report(
            [fm.Box(10e-9, 10e-9, 10e-9, name="box")],
            fm.FEM(order=1, hmax=2e-9),
            airbox=AirboxOptions(maximum_element_size=10e-9),
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "box", "marker": 1}],
            build_mode="single_geometry_occ",
            fallbacks_triggered=[],
            mesh_options=explicit,
        )
        algorithm = report.to_dict()["algorithm_3d"]
        self.assertEqual(algorithm["requested"], ALGO_3D_MMG3D)
        self.assertEqual(algorithm["effective"], ALGO_3D_HXT)
        self.assertIsNotNone(algorithm["fallback_reason"])

    def test_shared_domain_report_marks_thin_film_tetrahedral_method(self) -> None:
        geometry = fm.Box(100e-9, 40e-9, 2e-9, name="free_layer")
        mesh_options = MeshOptions(
            mesh_strategy="thin_film_tetrahedral",
            through_thickness_elements=1,
            smoothing_steps=1,
        )
        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=AirboxOptions(maximum_element_size=100e-9),
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "free_layer", "marker": 1}],
            build_mode="conformal_occ",
            fallbacks_triggered=[],
            mesh_options=mesh_options,
        )

        statuses = {
            (status.kind, status.scope): status
            for status in report.operation_statuses
        }
        thin_film_status = statuses[("thin_film", "free_layer")]
        self.assertEqual(thin_film_status.status, "applied")
        self.assertEqual(thin_film_status.actual_method, "feature_aware_tetrahedral")
        self.assertNotIn(("swept_prism", "free_layer"), statuses)
        diagnostics = report.to_dict()["thin_film_diagnostics"]  # type: ignore[index]
        self.assertEqual(diagnostics[0]["requested_method"], "thin_film_tetrahedral")
        self.assertEqual(diagnostics[0]["actual_method"], "feature_aware_tetrahedral")
        self.assertNotIn(
            "thin-film object is using free tetrahedral meshing",
            "\n".join(diagnostics[0]["warnings"]),
        )

    def test_shared_domain_report_marks_sphere_airbox_degraded_on_geo_fallback(self) -> None:
        geometry = fm.Box(40e-9, 40e-9, 10e-9, name="free_layer")
        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=AirboxOptions(
                shape="sphere",
                maximum_element_size=100e-9,
                minimum_element_size=10e-9,
            ),
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "free_layer", "marker": 1}],
            build_mode="component_aware",
            fallbacks_triggered=[],
            mesh_options=MeshOptions(),
        )

        statuses = {
            (entry["kind"], entry["scope"]): entry
            for entry in report.to_dict()["operation_statuses"]  # type: ignore[index]
        }
        airbox_shape = statuses[("airbox_shape", "global")]
        self.assertEqual(airbox_shape["status"], "degraded")
        self.assertEqual(airbox_shape["requested_method"], "sphere")
        self.assertEqual(airbox_shape["actual_method"], "bbox")
        self.assertIn("approximates spherical airbox", airbox_shape["reason"])

    def test_shared_domain_report_marks_component_fields_ignored_on_concatenated_fallback(self) -> None:
        geometry = fm.Box(40e-9, 40e-9, 10e-9, name="film")
        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=AirboxOptions(maximum_element_size=100e-9),
            mesh_workflow={
                "per_geometry": [
                    {
                        "geometry": "film",
                        "edge_hmax": 5e-9,
                        "edge_thickness": 5e-9,
                        "corner_hmax": 5e-9,
                        "corner_extent": 5e-9,
                    }
                ]
            },
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "film", "marker": 1}],
            build_mode="concatenated_stl_fallback",
            fallbacks_triggered=["conformal_occ_failed", "component_aware_import_failed"],
            mesh_options=MeshOptions(),
        )

        self.assertTrue(report.degraded)
        self.assertIn("conformal_occ_failed", report.fallbacks_triggered)
        statuses = {
            (entry["kind"], entry["scope"], entry["requested_method"]): entry
            for entry in report.to_dict()["operation_statuses"]  # type: ignore[index]
        }
        field_status = statuses[("size_field", "film", "component_edge_corner_refinement")]
        self.assertEqual(field_status["status"], "ignored")
        self.assertEqual(
            field_status["reason"],
            "requires_component_tags_unavailable_in_concatenated_stl_fallback",
        )

    def test_shared_domain_report_ignores_boundary_layer_without_targets(self) -> None:
        geometry = fm.Box(2.0, 2.0, 2.0, name="free_layer")
        mesh_options = MeshOptions(
            boundary_layer_count=3,
            boundary_layer_thickness=1e-9,
            boundary_layer_stretching=1.3,
        )
        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=None,
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "free_layer", "marker": 1}],
            build_mode="component_aware",
            fallbacks_triggered=[],
            mesh_options=mesh_options,
        )
        statuses = {
            (entry["kind"], entry["scope"]): entry
            for entry in report.to_dict()["operation_statuses"]  # type: ignore[index]
        }
        boundary_layer = statuses[("boundary_layer", "global")]
        self.assertEqual(boundary_layer["status"], "ignored")
        self.assertIn("no explicit boundary-layer target", boundary_layer["reason"])
        self.assertIsNone(boundary_layer["details"]["target_selector"])
        self.assertEqual(boundary_layer["details"]["experimental"], True)

    def test_shared_domain_report_marks_boundary_layer_applied_with_targets(self) -> None:
        geometry = fm.Box(2.0, 2.0, 2.0, name="free_layer")
        mesh_options = MeshOptions(
            boundary_layer_count=3,
            boundary_layer_thickness=1e-9,
            boundary_layer_stretching=1.3,
            boundary_layer_target_surface_tags=[11, 12],
        )
        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=None,
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "free_layer", "marker": 1}],
            build_mode="component_aware",
            fallbacks_triggered=[],
            mesh_options=mesh_options,
        )
        statuses = {
            (entry["kind"], entry["scope"]): entry
            for entry in report.to_dict()["operation_statuses"]  # type: ignore[index]
        }
        boundary_layer = statuses[("boundary_layer", "global")]
        self.assertEqual(boundary_layer["status"], "applied")
        self.assertEqual(boundary_layer["details"]["target_selector"], "explicit_surfaces_or_curves")
        self.assertEqual(boundary_layer["details"]["target_surface_tags"], [11, 12])

    def test_shared_domain_report_marks_boundary_layer_degraded_from_realization(self) -> None:
        geometry = fm.Box(2.0, 2.0, 2.0, name="free_layer")
        mesh_options = MeshOptions(
            boundary_layer_count=3,
            boundary_layer_thickness=1e-9,
            boundary_layer_stretching=1.3,
            boundary_layer_target_surface_tags=[11, 12],
        )
        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=None,
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "free_layer", "marker": 1}],
            build_mode="component_aware",
            fallbacks_triggered=[],
            mesh_options=mesh_options,
            boundary_layer_result={
                "field_id": 42,
                "status": "degraded",
                "reason": "setAsBoundaryLayer unavailable: test",
            },
        )
        statuses = {
            (entry["kind"], entry["scope"]): entry
            for entry in report.to_dict()["operation_statuses"]  # type: ignore[index]
        }
        boundary_layer = statuses[("boundary_layer", "global")]
        self.assertEqual(boundary_layer["status"], "degraded")
        self.assertEqual(boundary_layer["actual_method"], "background_size_field")
        self.assertIn("setAsBoundaryLayer unavailable", boundary_layer["reason"])
        self.assertEqual(boundary_layer["details"]["gmsh_field_id"], 42)

    def test_shared_domain_report_serializes_selector_and_orphan_diagnostics(self) -> None:
        geometry = fm.Box(2.0, 2.0, 2.0, name="free_layer")
        selector = fm.mesh.nearest_surface_to_point(
            point=(1.0, 0.0, 0.0),
            geometry="free_layer",
        )
        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=None,
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "free_layer", "marker": 1}],
            build_mode="component_aware",
            fallbacks_triggered=[],
            mesh_options=MeshOptions(
                boundary_layer_count=3,
                boundary_layer_thickness=1e-9,
                boundary_layer_target_surface_selectors=[selector],
            ),
            selector_resolution=[
                {
                    "selector": selector,
                    "dimension": 2,
                    "candidate_count": 6,
                    "resolved_tags": [11],
                    "distances": [0.0],
                    "closest_points": [1.0, 0.0, 0.0],
                }
            ],
            orphan_entities=[{"dimension": 2, "tag": 99}],
        )

        payload = report.to_dict()
        self.assertEqual(payload["selector_resolution"][0]["resolved_tags"], [11])
        self.assertEqual(payload["orphan_entities"], [{"dimension": 2, "tag": 99}])
        statuses = {
            (entry["kind"], entry["scope"]): entry
            for entry in payload["operation_statuses"]  # type: ignore[index]
        }
        boundary_layer = statuses[("boundary_layer", "global")]
        self.assertEqual(boundary_layer["status"], "applied")
        self.assertEqual(boundary_layer["details"]["target_selector"], "semantic_selectors")
        self.assertEqual(boundary_layer["details"]["target_surface_selectors"], [selector])

    def test_shared_domain_report_marks_unresolved_selector_boundary_layer_ignored(self) -> None:
        geometry = fm.Box(2.0, 2.0, 2.0, name="free_layer")
        selector = fm.mesh.nearest_surface_to_point(
            point=(1.0, 0.0, 0.0),
            geometry="missing",
        )
        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=None,
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "free_layer", "marker": 1}],
            build_mode="component_aware",
            fallbacks_triggered=[],
            mesh_options=MeshOptions(
                boundary_layer_count=3,
                boundary_layer_thickness=1e-9,
                boundary_layer_target_surface_selectors=[selector],
            ),
            selector_resolution=[
                {
                    "selector": selector,
                    "dimension": 2,
                    "candidate_count": 0,
                    "resolved_tags": [],
                    "distances": [],
                    "closest_points": [],
                }
            ],
            orphan_entities=[],
        )

        statuses = {
            (entry["kind"], entry["scope"]): entry
            for entry in report.to_dict()["operation_statuses"]  # type: ignore[index]
        }
        boundary_layer = statuses[("boundary_layer", "global")]
        self.assertEqual(boundary_layer["status"], "ignored")
        self.assertIn("no boundary-layer selector resolved", boundary_layer["reason"])

    def test_remesh_cli_size_field_parser_builds_canonical_arrays(self) -> None:
        size_field = _size_field_from_dict(
            {
                "node_coords": [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
                "h_values": [2.0e-9, 4.0e-9],
            }
        )

        self.assertIsInstance(size_field, SizeFieldData)
        self.assertEqual(size_field.node_coords.shape, (2, 3))
        self.assertEqual(size_field.h_values.shape, (2,))
        self.assertAlmostEqual(float(size_field.h_values[0]), 2.0e-9)

    def test_remesh_cli_payload_includes_generation_mode_and_provenance(self) -> None:
        mesh = self._unit_tet_mesh()

        payload = _mesh_result_payload(
            mesh,
            mesh_name="adaptive_mesh",
            generation_mode="adaptive_size_field",
            mesh_provenance={"geometry_kind": "box", "order": 1, "hmax": 5e-9},
            size_field_stats={"n_nodes": 4, "h_min": 2e-9, "h_max": 5e-9, "h_mean": 3e-9},
        )

        self.assertEqual(payload["mesh_name"], "adaptive_mesh")
        self.assertEqual(payload["generation_mode"], "adaptive_size_field")
        self.assertEqual(payload["mesh_provenance"]["geometry_kind"], "box")
        self.assertEqual(payload["size_field_stats"]["n_nodes"], 4)

    def test_remesh_cli_payload_spills_large_topology_to_artifact(self) -> None:
        mesh = self._unit_tet_mesh()

        with tempfile.TemporaryDirectory() as tmp_dir:
            payload = _mesh_result_payload(
                mesh,
                mesh_name="large_mesh",
                generation_mode="manual_remesh",
                mesh_provenance={"geometry_kind": "box", "order": 1, "hmax": 0.1},
                topology_artifact_dir=Path(tmp_dir),
                inline_topology_max_bytes=1,
            )

            artifact = payload.get("topology_artifact")
            self.assertIsInstance(artifact, dict)
            artifact_path = Path(artifact["path"])
            self.assertTrue(artifact_path.is_file())
            self.assertEqual(payload["nodes"], [])
            self.assertNotIn("elements", payload)
            self.assertNotIn("boundary_faces", payload)
            self.assertEqual(payload["cell_types"], [])
            self.assertEqual(payload["facet_types"], [])

            artifact_payload = json.loads(artifact_path.read_text(encoding="utf-8"))
            self.assertEqual(artifact_payload["mesh_name"], "large_mesh")
            self.assertEqual(artifact_payload["nodes"], mesh.nodes.tolist())
            self.assertNotIn("elements", artifact_payload)
            self.assertNotIn("boundary_faces", artifact_payload)
            self.assertEqual(artifact_payload["cell_types"], mesh.cell_types.tolist())
            self.assertEqual(artifact_payload["cell_offsets"], mesh.cell_offsets.tolist())
            self.assertEqual(artifact_payload["cell_nodes"], mesh.cell_nodes.tolist())
            self.assertEqual(artifact_payload["element_markers"], mesh.element_markers.tolist())
            self.assertEqual(artifact_payload["facet_types"], mesh.facet_types.tolist())
            self.assertEqual(artifact_payload["facet_roles"], mesh.facet_roles.tolist())
            self.assertEqual(artifact_payload["facet_offsets"], mesh.facet_offsets.tolist())
            self.assertEqual(artifact_payload["facet_nodes"], mesh.facet_nodes.tolist())
            self.assertEqual(artifact_payload["boundary_markers"], mesh.boundary_markers.tolist())

    def test_topology_artifact_publication_cleans_temp_on_replace_failure(self) -> None:
        mesh = self._unit_tet_mesh()

        with tempfile.TemporaryDirectory() as tmp_dir:
            with patch.object(remesh_cli_module.os, "replace", side_effect=OSError("replace failed")):
                with self.assertRaises(OSError):
                    remesh_cli_module._write_topology_artifact_if_needed(
                        mesh,
                        mesh_name="replace_failure",
                        topology_artifact_dir=tmp_dir,
                        inline_topology_max_bytes=1,
                    )

            self.assertEqual(list(Path(tmp_dir).iterdir()), [])

    def test_remesh_cli_payload_preserves_shared_domain_region_markers(self) -> None:
        mesh = self._unit_tet_mesh()

        payload = _mesh_result_payload(
            mesh,
            mesh_name="study_domain",
            generation_mode="shared_domain_manual_remesh",
            mesh_provenance={"geometry_kind": "shared_domain", "order": 1, "hmax": 5e-9},
            region_markers=[
                {"geometry_name": "left", "marker": 1},
                {"geometry_name": "right", "marker": 2},
            ],
        )

        self.assertEqual(payload["mesh_name"], "study_domain")
        self.assertEqual(payload["generation_mode"], "shared_domain_manual_remesh")
        self.assertEqual(len(payload["region_markers"]), 2)
        self.assertEqual(payload["region_markers"][0]["geometry_name"], "left")
        self.assertEqual(payload["region_markers"][1]["marker"], 2)

    def test_remesh_cli_describes_start_of_job(self) -> None:
        self.assertEqual(
            _describe_remesh_job("manual_remesh", 20e-9, 1),
            "Remesh: accepted - mode=manual_remesh, maximum_element_size=2.000e-08, order=P1",
        )

    def test_remesh_cli_describes_shared_domain_airbox_scope(self) -> None:
        self.assertEqual(
            _describe_remesh_job(
                "shared_domain_manual_remesh",
                20e-9,
                1,
                declared_universe={"airbox_hmax": 60e-9},
            ),
            "Remesh: accepted - mode=shared_domain_manual_remesh, maximum_element_size=2.000e-08, order=P1, "
            "scope=shared_domain, body_maximum_element_size=2.000e-08, airbox_maximum_element_size=6.000e-08",
        )

    def test_remesh_cli_describes_shared_domain_local_object_overrides(self) -> None:
        self.assertEqual(
            _describe_remesh_job(
                "shared_domain_manual_remesh",
                20e-9,
                1,
                declared_universe={"airbox_hmax": 60e-9},
                mesh_options={
                    "per_geometry": [
                        {"geometry": "left", "mode": "custom", "hmax": "8e-9"},
                        {"geometry": "right", "mode": "inherit", "hmax": ""},
                    ]
                },
            ),
            "Remesh: accepted - mode=shared_domain_manual_remesh, maximum_element_size=2.000e-08, order=P1, "
            "scope=shared_domain, body_maximum_element_size=2.000e-08, airbox_maximum_element_size=6.000e-08, local_object_overrides=1",
        )

    def test_remesh_cli_shared_domain_manual_remesh_uses_component_aware_path(self) -> None:
        mesh = self._unit_tet_mesh()
        config = {
            "mode": "shared_domain_manual_remesh",
            "mesh_name": "study_domain",
            "hmax": 20e-9,
            "order": 1,
            "mesh_options": {},
            "declared_universe": {"mode": "manual", "size": [8.0, 8.0, 8.0], "center": [0.0, 0.0, 0.0]},
            "geometries": [
                {"kind": "box", "size": [1.0, 1.0, 1.0], "name": "left"},
            ],
            "object_regions": [
                {
                    "region_id": "left:core",
                    "owner_geometry_name": "left",
                    "enabled": True,
                    "realization_policy": "conformal",
                    "shape": {
                        "kind": "box",
                        "center": [0.0, 0.0, 0.0],
                        "size": [0.5, 0.5, 0.5],
                    },
                }
            ],
        }
        stdout = io.StringIO()

        class _FakeLibC:
            @staticmethod
            def fflush(_stream: object) -> int:
                return 0

        with patch.object(remesh_cli_module.sys, "stdin", io.StringIO(json.dumps(config))), patch.object(
            remesh_cli_module.sys, "stdout", stdout
        ), patch.object(
            remesh_cli_module, "emit_progress"
        ), patch.object(
            remesh_cli_module.os, "dup", return_value=101
        ), patch.object(
            remesh_cli_module.os, "open", return_value=102
        ), patch.object(
            remesh_cli_module.os, "dup2"
        ), patch.object(
            remesh_cli_module.os, "close"
        ), patch.object(
            remesh_cli_module.os, "fdopen", return_value=stdout
        ), patch(
            "ctypes.CDLL",
            return_value=_FakeLibC(),
        ), patch.object(
            remesh_cli_module,
            "realize_fem_domain_mesh_asset_from_components_with_report",
            return_value=(
                mesh,
                [{"geometry_name": "left", "marker": 1}],
                SharedDomainBuildReport(
                    build_mode="component_aware",
                    fallbacks_triggered=[],
                    effective_airbox_target=ResolvedAirboxTarget(hmax=20e-9, hmin=None, growth_rate=None),
                    effective_per_object_targets={
                        "left": ResolvedSharedObjectTarget(
                            geometry_name="left",
                            hmax=20e-9,
                            interface_hmax=None,
                            transition_distance=None,
                            source="study_default",
                            marker=1,
                        )
                    },
                    used_size_field_kinds=[],
                    object_region_markers=[
                        {"geometry_name": "left:core", "marker": 2}
                    ],
                    magnetic_submesh_signatures=[
                        {
                            "geometry_name": "left",
                            "marker": 1,
                            "node_count": 4,
                            "tetra_count": 1,
                            "edge_count": 6,
                            "coordinate_quantization_m": 1.0e-12,
                            "digest": "abc123",
                        }
                    ],
                ),
            ),
        ) as component_call:
            remesh_cli_module.main()

        component_call.assert_called_once()
        self.assertEqual(
            component_call.call_args.kwargs["object_regions"][0]["region_id"],
            "left:core",
        )
        payload = json.loads(stdout.getvalue())
        self.assertEqual(payload["generation_mode"], "shared_domain_manual_remesh")
        self.assertEqual(payload["region_markers"][0]["geometry_name"], "left")
        self.assertEqual(
            payload["object_region_markers"],
            [{"geometry_name": "left:core", "marker": 2}],
        )
        self.assertEqual(
            payload["mesh_provenance"]["magnetic_submesh_signatures"][0]["digest"],
            "abc123",
        )

    def test_shared_domain_local_size_fields_follow_per_geometry_hmax(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        right = fm.Box(4.0, 2.0, 2.0, name="right")

        fields = _shared_domain_local_size_fields(
            [left, right],
            default_hmax=20e-9,
            per_geometry=[
                {"geometry": "left", "mode": "custom", "hmax": "8e-9"},
                {"geometry": "right", "mode": "inherit", "hmax": ""},
            ],
        )

        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "Box")
        self.assertAlmostEqual(fields[0]["params"]["VIn"], 8e-9)
        self.assertAlmostEqual(fields[0]["params"]["VOut"], 20e-9)
        self.assertEqual(fields[0]["params"]["XMin"], -1.0)
        self.assertEqual(fields[0]["params"]["XMax"], 1.0)
        self.assertEqual(fields[0]["params"]["YMin"], -1.0)
        self.assertEqual(fields[0]["params"]["YMax"], 1.0)
        self.assertEqual(fields[0]["params"]["ZMin"], -1.0)
        self.assertEqual(fields[0]["params"]["ZMax"], 1.0)

    def test_component_aware_field_stack_uses_component_scoped_fields(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")

        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "per_geometry": [
                    {
                        "geometry": "left",
                        "bulk_hmax": "8e-9",
                        "interface_hmax": "4e-9",
                        "interface_thickness": "12e-9",
                        "transition_distance": "24e-9",
                    }
                ]
            },
            geometries=[left],
            default_hmax=20e-9,
            component_aware=True,
        )

        kinds = [field["kind"] for field in mesh_options.size_fields]
        self.assertEqual(
            kinds,
            ["ComponentVolumeConstant", "InterfaceShellThreshold", "TransitionShellThreshold"],
        )
        bulk_field = mesh_options.size_fields[0]["params"]
        self.assertEqual(bulk_field["GeometryName"], "left")
        self.assertAlmostEqual(bulk_field["VIn"], 8e-9)
        self.assertGreater(float(bulk_field["VOut"]), 1e21)

    def test_mesh_options_preserve_zero_smoothing_steps(self) -> None:
        geometry = fm.Box(2.0, 2.0, 2.0, name="left")
        mesh_options = _mesh_options_from_runtime_metadata(
            {"mesh_options": {"smoothing_steps": 0}},
            geometries=[geometry],
            default_hmax=20e-9,
            include_size_fields=False,
        )

        self.assertEqual(mesh_options.smoothing_steps, 0)

    def test_surface_prep_mesh_options_skip_component_only_size_fields(self) -> None:
        geometry = fm.ArchWaveguide(
            length=100e-9,
            width=40e-9,
            height=2e-9,
            arch_height=0.0,
            name="arch",
        )

        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "mesh_options": {},
                "per_geometry": [
                    {
                        "geometry": "arch",
                        "algorithm_3d": ALGO_3D_HXT,
                        "minimum_element_size": 1e-9,
                        "edge_hmax": "1e-9",
                        "edge_thickness": "6e-9",
                    }
                ],
            },
            geometries=[geometry],
            default_hmax=200e-9,
            component_aware=False,
            include_size_fields=False,
        )

        self.assertEqual(mesh_options.algorithm_3d, ALGO_3D_HXT)
        self.assertIsNone(mesh_options.hmin)
        self.assertEqual(len(mesh_options.lower_bound_fields), 1)
        self.assertEqual(
            mesh_options.lower_bound_fields[0]["params"]["MinimumElementSize"],
            1e-9,
        )
        self.assertEqual(mesh_options.size_fields, [])

    def test_non_component_fallback_skips_edge_corner_size_fields(self) -> None:
        geometry = fm.ArchWaveguide(
            length=100e-9,
            width=40e-9,
            height=2e-9,
            arch_height=0.0,
            name="arch",
        )

        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "mesh_options": {},
                "per_geometry": [
                    {
                        "geometry": "arch",
                        "hmax": 20e-9,
                        "edge_hmax": 5e-9,
                        "edge_thickness": 5e-9,
                        "corner_hmax": 5e-9,
                        "corner_extent": 5e-9,
                    }
                ],
            },
            geometries=[geometry],
            default_hmax=500e-9,
            component_aware=False,
        )

        kinds = [field["kind"] for field in mesh_options.size_fields]
        self.assertNotIn("EdgeDistanceThreshold", kinds)
        self.assertNotIn("CornerDistanceThreshold", kinds)

    @unittest.skipUnless(_has_trimesh, "trimesh not installed")
    def test_occ_failure_with_edge_corner_reports_degraded_fallback_not_secondary_error(self) -> None:
        geometry = fm.Box((100e-9, 40e-9, 2e-9), name="arch")
        fallback_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [-10e-9, -5e-9, -0.4e-9],
                    [10e-9, -5e-9, -0.4e-9],
                    [0.0, 5e-9, -0.4e-9],
                    [0.0, 0.0, 0.4e-9],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray(
                [[0, 1, 2], [0, 1, 3], [0, 2, 3], [1, 2, 3]],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 10], dtype=np.int32),
        )

        with patch(
            "fullmag.meshing._gmsh_occ.is_occ_compatible",
            return_value=True,
        ), patch(
            "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
            side_effect=RuntimeError("forced OCC failure"),
        ), patch(
            "fullmag.meshing.asset_pipeline.generate_shared_domain_mesh_from_components",
            side_effect=RuntimeError("forced component-aware failure"),
        ), patch(
            "fullmag.meshing.gmsh_bridge.generate_mesh_from_file",
            return_value=fallback_mesh,
        ):
            mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                [geometry],
                fm.FEM(order=1, hmax=20e-9),
                study_universe={
                    "mode": "manual",
                    "size": [200e-9, 120e-9, 60e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 80e-9,
                    "airbox_hmin": 10e-9,
                },
                mesh_workflow={
                    "per_geometry": [
                        {
                            "geometry": "arch",
                            "hmax": 20e-9,
                            "edge_hmax": 5e-9,
                            "edge_thickness": 5e-9,
                            "corner_hmax": 5e-9,
                            "corner_extent": 5e-9,
                        }
                    ]
                },
            )

        self.assertEqual(mesh.n_elements, 1)
        self.assertEqual(region_markers, [{"geometry_name": "arch", "marker": 1}])
        self.assertEqual(report.build_mode, "concatenated_stl_fallback")
        self.assertIn("conformal_occ_failed", report.fallbacks_triggered)
        self.assertIn("component_aware_import_failed", report.fallbacks_triggered)
        self.assertTrue(report.degraded)
        self.assertFalse(
            any(
                status.reason == "edge/corner refinement currently requires component-aware shared-domain meshing"
                for status in report.operation_statuses
            )
        )
        self.assertTrue(
            any(
                status.reason == "requires_component_tags_unavailable_in_concatenated_stl_fallback"
                and status.status == "ignored"
                for status in report.operation_statuses
            )
        )

    def test_transition_distance_zero_disables_auto_transition_field(self) -> None:
        geometry = fm.Box(size=(100e-9, 80e-9, 2e-9), name="film")

        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "per_geometry": [
                    {
                        "geometry": "film",
                        "hmax": 20e-9,
                        "maximum_element_size": 20e-9,
                        "transition_distance": 0.0,
                    }
                ],
            },
            geometries=[geometry],
            default_hmax=500e-9,
            component_aware=True,
        )

        kinds = [field["kind"] for field in mesh_options.size_fields]
        self.assertIn("ComponentVolumeConstant", kinds)
        self.assertNotIn("TransitionShellThreshold", kinds)

    @unittest.skipUnless(_has_trimesh, "trimesh not installed")
    def test_arch_waveguide_surface_triangulation_respects_surface_hmax(self) -> None:
        trimesh = _import_trimesh()
        geometry = fm.ArchWaveguide(
            length=10e-9,
            width=4e-9,
            height=2e-9,
            arch_height=0.0,
            name="arch",
        )

        mesh = _geometry_to_trimesh(
            geometry,
            trimesh,
            surface_maximum_element_size=2e-9,
        )
        edges = mesh.edges_unique
        lengths = np.linalg.norm(
            np.asarray(mesh.vertices[edges[:, 0]]) - np.asarray(mesh.vertices[edges[:, 1]]),
            axis=1,
        )

        self.assertGreater(len(mesh.vertices), 4 * 48)
        self.assertLessEqual(float(lengths.max()), 3.0e-9)

    def test_runtime_mesh_options_preserve_single_object_swept_controls(self) -> None:
        geometry = fm.ArchWaveguide(
            length=100e-9,
            width=40e-9,
            height=2e-9,
            arch_height=20e-9,
            name="arch",
        )

        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "mesh_options": {},
                "per_geometry": [
                    {
                        "geometry": "arch",
                        "mesh_strategy": "swept_prism",
                        "through_thickness_elements": 1,
                        "through_thickness_distribution": "fixed",
                        "through_thickness_element_ratio": 1.0,
                        "sweep_face_meshing": "triangular",
                    }
                ],
            },
            geometries=[geometry],
            default_hmax=20e-9,
            component_aware=True,
        )

        self.assertEqual(mesh_options.mesh_strategy, "swept_prism")
        self.assertEqual(mesh_options.through_thickness_elements, 1)
        self.assertEqual(mesh_options.through_thickness_distribution, "fixed")
        self.assertEqual(mesh_options.through_thickness_element_ratio, 1.0)
        self.assertEqual(mesh_options.sweep_face_meshing, "triangular")

    def test_runtime_mesh_options_preserve_single_object_gmsh_controls(self) -> None:
        geometry = fm.ArchWaveguide(
            length=100e-9,
            width=40e-9,
            height=2e-9,
            arch_height=0.0,
            name="arch",
        )

        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "mesh_options": {},
                "per_geometry": [
                    {
                        "geometry": "arch",
                        "algorithm_2d": 6,
                        "algorithm_3d": ALGO_3D_HXT,
                        "minimum_element_size": 2e-9,
                        "size_factor": 0.8,
                        "size_from_curvature": 12,
                        "curvature_factor": 0.5,
                        "maximum_element_growth_rate": 1.3,
                        "narrow_regions": 2,
                        "narrow_region_resolution": 1.0,
                        "smoothing_steps": 4,
                        "optimize": "Netgen",
                        "optimize_iterations": 6,
                        "compute_quality": True,
                        "per_element_quality": False,
                    }
                ],
            },
            geometries=[geometry],
            default_hmax=20e-9,
            component_aware=True,
        )

        self.assertEqual(mesh_options.algorithm_2d, 6)
        self.assertEqual(mesh_options.algorithm_3d, ALGO_3D_HXT)
        self.assertIsNone(mesh_options.hmin)
        self.assertEqual(len(mesh_options.lower_bound_fields), 1)
        self.assertEqual(
            mesh_options.lower_bound_fields[0]["params"]["MinimumElementSize"],
            2e-9,
        )
        self.assertEqual(mesh_options.size_factor, 0.8)
        self.assertEqual(mesh_options.size_from_curvature, 12)
        self.assertEqual(mesh_options.curvature_factor, 0.5)
        self.assertEqual(mesh_options.growth_rate, 1.3)
        self.assertEqual(mesh_options.narrow_regions, 2)
        self.assertEqual(mesh_options.narrow_region_resolution, 1.0)
        self.assertEqual(mesh_options.smoothing_steps, 4)
        self.assertEqual(mesh_options.optimize, "Netgen")
        self.assertEqual(mesh_options.optimize_iters, 6)
        self.assertTrue(mesh_options.compute_quality)
        self.assertFalse(mesh_options.per_element_quality)

    def test_runtime_mesh_options_preserve_single_object_recipe_gmsh_controls(self) -> None:
        geometry = fm.ArchWaveguide(
            length=100e-9,
            width=40e-9,
            height=2e-9,
            arch_height=0.0,
            name="arch",
        )

        mesh_options = _mesh_options_from_runtime_metadata(
            {"mesh_options": {}, "per_geometry": []},
            geometries=[geometry],
            default_hmax=20e-9,
            component_aware=True,
            per_object_recipes={
                "arch": PerObjectMeshRecipe(
                    minimum_element_size=2e-9,
                    algorithm_2d=6,
                    algorithm_3d=ALGO_3D_HXT,
                    size_factor=0.8,
                    size_from_curvature=12,
                    curvature_factor=0.5,
                    growth_rate=1.3,
                    narrow_regions=2,
                    narrow_region_resolution=1.0,
                    smoothing_steps=4,
                    optimize="Netgen",
                    optimize_iters=6,
                ),
            },
        )

        self.assertEqual(mesh_options.algorithm_2d, 6)
        self.assertEqual(mesh_options.algorithm_3d, ALGO_3D_HXT)
        self.assertIsNone(mesh_options.hmin)
        self.assertEqual(len(mesh_options.lower_bound_fields), 1)
        self.assertEqual(
            mesh_options.lower_bound_fields[0]["params"]["MinimumElementSize"],
            2e-9,
        )
        self.assertEqual(mesh_options.size_factor, 0.8)
        self.assertEqual(mesh_options.size_from_curvature, 12)
        self.assertEqual(mesh_options.curvature_factor, 0.5)
        self.assertEqual(mesh_options.growth_rate, 1.3)
        self.assertEqual(mesh_options.narrow_regions, 2)
        self.assertEqual(mesh_options.narrow_region_resolution, 1.0)
        self.assertEqual(mesh_options.smoothing_steps, 4)
        self.assertEqual(mesh_options.optimize, "Netgen")
        self.assertEqual(mesh_options.optimize_iters, 6)

    def test_size_only_recipe_inherits_global_quality_flags(self) -> None:
        geometry = fm.Box(20e-9, 20e-9, 5e-9, name="sample")

        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "mesh_options": {
                    "compute_quality": True,
                    "per_element_quality": True,
                },
                "per_geometry": [],
            },
            geometries=[geometry],
            default_hmax=20e-9,
            component_aware=True,
            per_object_recipes={
                "sample": PerObjectMeshRecipe(maximum_element_size=10e-9),
            },
        )

        self.assertTrue(mesh_options.compute_quality)
        self.assertTrue(mesh_options.per_element_quality)

    def test_runtime_mesh_options_reject_conflicting_recipe_global_controls(self) -> None:
        left = fm.Box(20e-9, 20e-9, 5e-9, name="left")
        right = fm.Box(20e-9, 20e-9, 5e-9, name="right")

        with self.assertRaisesRegex(
            ValueError,
            "per-object algorithm_3d values must match",
        ):
            _mesh_options_from_runtime_metadata(
                {"mesh_options": {}, "per_geometry": []},
                geometries=[left, right],
                default_hmax=20e-9,
                component_aware=True,
                per_object_recipes={
                    "left": PerObjectMeshRecipe(algorithm_3d=ALGO_3D_HXT),
                    "right": PerObjectMeshRecipe(algorithm_3d=ALGO_3D_DELAUNAY),
                },
            )

    def test_remesh_cli_mesh_options_preserve_swept_and_boundary_layer_controls(self) -> None:
        mesh_options = _mesh_options_from_dict(
            {
                "mesh_strategy": "swept_prism",
                "through_thickness_elements": 3,
                "through_thickness_distribution": "exponential",
                "through_thickness_element_ratio": 1.4,
                "through_thickness_symmetric": True,
                "sweep_face_meshing": "quadrilateral",
                "sweep_source": "bottom",
                "sweep_destination": "top",
                "boundary_layer_count": 4,
                "boundary_layer_thickness": 1.5e-9,
                "boundary_layer_stretching": 1.25,
                "boundary_layer_target_surface_tags": [11, "12"],
                "boundary_layer_target_curve_tags": [21, "22"],
            }
        )

        self.assertEqual(mesh_options.mesh_strategy, "swept_prism")
        self.assertEqual(mesh_options.through_thickness_elements, 3)
        self.assertEqual(mesh_options.through_thickness_distribution, "exponential")
        self.assertEqual(mesh_options.through_thickness_element_ratio, 1.4)
        self.assertTrue(mesh_options.through_thickness_symmetric)
        self.assertEqual(mesh_options.sweep_face_meshing, "quadrilateral")
        self.assertEqual(mesh_options.sweep_source, "bottom")
        self.assertEqual(mesh_options.sweep_destination, "top")
        self.assertEqual(mesh_options.boundary_layer_count, 4)
        self.assertEqual(mesh_options.boundary_layer_thickness, 1.5e-9)
        self.assertEqual(mesh_options.boundary_layer_stretching, 1.25)
        self.assertEqual(mesh_options.boundary_layer_target_surface_tags, [11, 12])
        self.assertEqual(mesh_options.boundary_layer_target_curve_tags, [21, 22])

    def test_component_aware_field_stack_matches_builder_name_to_geom_alias(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left_geom")

        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "per_geometry": [
                    {
                        "geometry": "left",
                        "mode": "custom",
                        "hmax": "5e-9",
                    }
                ]
            },
            geometries=[left],
            default_hmax=20e-9,
            component_aware=True,
        )

        kinds = [field["kind"] for field in mesh_options.size_fields]
        # Plain per-object hmax should not auto-refine the neighboring airbox.
        self.assertEqual(kinds, ["ComponentVolumeConstant"])
        self.assertEqual(mesh_options.size_fields[0]["params"]["GeometryName"], "left_geom")
        self.assertAlmostEqual(mesh_options.size_fields[0]["params"]["VIn"], 5e-9)

    def test_effective_shared_domain_targets_match_builder_name_to_geom_alias(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left_geom")

        _airbox_target, effective_targets = _resolve_effective_shared_domain_targets(
            [left],
            fm.FEM(order=1, hmax=20e-9),
            airbox=None,
            mesh_workflow={
                "per_geometry": [
                    {
                        "geometry": "left",
                        "mode": "custom",
                        "hmax": "5e-9",
                        "interface_hmax": "3e-9",
                        "interface_thickness": "7e-9",
                        "transition_growth": "1.5",
                    }
                ]
            },
            per_object_recipes=None,
        )

        self.assertAlmostEqual(effective_targets["left_geom"]["hmax"], 5e-9)
        self.assertAlmostEqual(effective_targets["left_geom"]["interface_hmax"], 3e-9)
        self.assertAlmostEqual(effective_targets["left_geom"]["interface_thickness"], 7e-9)
        self.assertIsNone(effective_targets["left_geom"]["transition_distance"])
        self.assertAlmostEqual(effective_targets["left_geom"]["transition_growth"], 1.5)
        self.assertEqual(effective_targets["left_geom"]["source"], "local_override")

    def test_apply_mesh_options_falls_back_from_mmg3d_when_size_fields_are_active(self) -> None:
        class _FakeOptionsApi:
            def __init__(self) -> None:
                self.values: dict[str, float] = {}

            def setNumber(self, key: str, value: float) -> None:
                self.values[key] = float(value)

        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next_id = 1
                self.background: int | None = None
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, _kind: str) -> int:
                field_id = self._next_id
                self._next_id += 1
                return field_id

            def setNumber(self, _field_id: int, _key: str, _value: float) -> None:
                return None

            def setNumbers(self, _field_id: int, _key: str, _values: object) -> None:
                return None

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value
                return None

            def setAsBackgroundMesh(self, field_id: int) -> None:
                self.background = field_id

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "option": _FakeOptionsApi(),
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": fake_field_api})()},
                )(),
            },
        )()

        _apply_mesh_options(
            fake_gmsh,
            hmax=20e-9,
            order=1,
            opts=MeshOptions(
                algorithm_3d=ALGO_3D_MMG3D,
                size_fields=[
                    {
                        "kind": "Box",
                        "params": {
                            "VIn": 8e-9,
                            "VOut": 20e-9,
                            "XMin": -1.0,
                            "XMax": 1.0,
                            "YMin": -1.0,
                            "YMax": 1.0,
                            "ZMin": -1.0,
                            "ZMax": 1.0,
                            "Source": "test_metadata",
                        },
                    }
                ],
            ),
        )

        self.assertEqual(fake_gmsh.option.values["Mesh.Algorithm3D"], float(ALGO_3D_HXT))
        self.assertIsNotNone(fake_field_api.background)
        self.assertNotIn((1, "Source"), fake_field_api.strings)

    def test_apply_mesh_options_scales_box_field_coordinates(self) -> None:
        class _FakeOptionsApi:
            def __init__(self) -> None:
                self.values: dict[str, float] = {}

            def setNumber(self, key: str, value: float) -> None:
                self.values[key] = float(value)

        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next_id = 1
                self.background: int | None = None
                self.numbers: dict[tuple[int, str], float | list[float]] = {}

            def add(self, _kind: str) -> int:
                field_id = self._next_id
                self._next_id += 1
                return field_id

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setAsBackgroundMesh(self, field_id: int) -> None:
                self.background = field_id

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "option": _FakeOptionsApi(),
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": fake_field_api})()},
                )(),
            },
        )()

        _apply_mesh_options(
            fake_gmsh,
            hmax=500e-9,
            order=1,
            hscale=1e6,
            opts=MeshOptions(
                size_fields=[
                    {
                        "kind": "Box",
                        "params": {
                            "VIn": 45e-9,
                            "VOut": 500e-9,
                            "XMin": -1.25e-6,
                            "XMax": 1.25e-6,
                            "YMin": -0.5e-6,
                            "YMax": 0.5e-6,
                            "ZMin": 1e-9,
                            "ZMax": 91e-9,
                        },
                    }
                ],
            ),
        )

        self.assertAlmostEqual(fake_field_api.numbers[(1, "VIn")], 0.045)
        self.assertAlmostEqual(fake_field_api.numbers[(1, "XMin")], -1.25)
        self.assertAlmostEqual(fake_field_api.numbers[(1, "XMax")], 1.25)
        self.assertAlmostEqual(fake_field_api.numbers[(1, "ZMin")], 0.001)
        self.assertAlmostEqual(fake_field_api.numbers[(1, "ZMax")], 0.091)

    def test_apply_mesh_options_supports_component_restricted_cylinder(self) -> None:
        class _FakeOptionsApi:
            def __init__(self) -> None:
                self.values: dict[str, float] = {}

            def setNumber(self, key: str, value: float) -> None:
                self.values[key] = float(value)

        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next_id = 1
                self.background: int | None = None
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                field_id = self._next_id
                self._next_id += 1
                self.kinds[field_id] = kind
                return field_id

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setAsBackgroundMesh(self, field_id: int) -> None:
                self.background = field_id

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "option": _FakeOptionsApi(),
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": fake_field_api})()},
                )(),
            },
        )()

        _apply_mesh_options(
            fake_gmsh,
            hmax=500e-9,
            order=1,
            hscale=1e6,
            component_volume_tags={"arch_waveguide_geom": [42]},
            opts=MeshOptions(
                size_fields=[
                    {
                        "kind": "ComponentRestrictedCylinder",
                        "params": {
                            "GeometryName": "arch_waveguide_geom",
                            "VIn": 12e-9,
                            "VOut": 20e-9,
                            "Radius": 500e-9,
                            "XCenter": 125e-9,
                            "YCenter": -50e-9,
                            "ZCenter": 1e-9,
                        },
                    }
                ],
            ),
        )

        self.assertEqual(fake_field_api.kinds[1], "Cylinder")
        self.assertEqual(fake_field_api.kinds[2], "Restrict")
        self.assertAlmostEqual(fake_field_api.numbers[(1, "VIn")], 0.012)
        self.assertAlmostEqual(fake_field_api.numbers[(1, "VOut")], 0.02)
        self.assertAlmostEqual(fake_field_api.numbers[(1, "Radius")], 0.5)
        self.assertAlmostEqual(fake_field_api.numbers[(1, "XCenter")], 0.125)
        self.assertAlmostEqual(fake_field_api.numbers[(1, "YCenter")], -0.05)
        self.assertAlmostEqual(fake_field_api.numbers[(1, "ZCenter")], 0.001)
        self.assertEqual(fake_field_api.numbers[(1, "XAxis")], 0.0)
        self.assertEqual(fake_field_api.numbers[(1, "YAxis")], 0.0)
        self.assertEqual(fake_field_api.numbers[(1, "ZAxis")], 1.0)
        self.assertEqual(fake_field_api.numbers[(2, "InField")], 1.0)
        self.assertEqual(fake_field_api.numbers[(2, "VolumesList")], [42.0])
        self.assertEqual(fake_field_api.background, 2)

    def test_airbox_minimum_size_does_not_create_lower_bound_clamp(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": fake_field_api})()},
                )(),
            },
        )()

        _upper_fields, lower_fields = _add_airbox_volume_clamp_fields(
            fake_gmsh,
            air_volume_tags=[2],
            airbox=AirboxOptions(
                maximum_element_size=200e-9,
                minimum_element_size=40e-9,
            ),
        )

        self.assertEqual(lower_fields, [])

    def test_geometry_from_ir_preserves_imported_geometry_name(self) -> None:
        geometry = _geometry_from_ir(
            {
                "kind": "imported_geometry",
                "name": "nanoflower_left_geom",
                "source": "nanoflower.stl",
                "format": "stl",
                "scale": 1e-9,
            }
        )

        self.assertEqual(geometry.geometry_name, "nanoflower_left_geom")

    def test_geometry_from_ir_preserves_cylinder_axis_round_trip(self) -> None:
        geometry = _geometry_from_ir(
            {
                "kind": "cylinder",
                "name": "tilted",
                "radius": 2.0,
                "height": 5.0,
                "axis": [1.0, 1.0, 1.0],
            }
        )

        self.assertIsInstance(geometry, fm.Cylinder)
        self.assertEqual(geometry.to_ir()["axis"], [1.0 / (3.0**0.5)] * 3)

    def test_cylinder_rejects_zero_and_nonfinite_axis(self) -> None:
        with self.assertRaisesRegex(ValueError, "axis must be a non-zero finite vector"):
            fm.Cylinder(radius=1.0, height=2.0, axis=(0.0, 0.0, 0.0))
        with self.assertRaisesRegex(ValueError, "axis must be a non-zero finite vector"):
            fm.Cylinder(radius=1.0, height=2.0, axis=(float("nan"), 0.0, 1.0))

    def test_geometry_from_ir_reconstructs_waveguide_kinds(self) -> None:
        sin_geometry = _geometry_from_ir(
            {
                "kind": "sin_waveguide",
                "name": "sinus",
                "length": 10.0,
                "width": 2.0,
                "height": 1.0,
                "period": 8.0,
                "amplitude": 3.0,
                "phase": 0.5,
                "z0": -1.0,
            }
        )
        arch_geometry = _geometry_from_ir(
            {
                "kind": "arch_waveguide",
                "name": "arch",
                "length": 10.0,
                "width": 2.0,
                "height": 1.0,
                "arch_height": -4.0,
                "z0": 2.0,
            }
        )

        self.assertIsInstance(sin_geometry, fm.SinWaveguide)
        self.assertEqual(sin_geometry.geometry_name, "sinus")
        self.assertIsInstance(arch_geometry, fm.ArchWaveguide)
        self.assertEqual(arch_geometry.geometry_name, "arch")

    def test_resolve_mesh_size_controls_supports_comsol_like_presets(self) -> None:
        resolved = resolve_mesh_size_controls(MeshOptions(size_preset="finer"))

        self.assertIn("finer", MESH_SIZE_PRESETS)
        self.assertEqual(resolved["calibrate_for"], "general_physics")
        self.assertEqual(resolved["size_preset"], "finer")
        self.assertAlmostEqual(float(resolved["resolved_growth_rate"]), 1.4, places=6)
        self.assertEqual(int(resolved["resolved_size_from_curvature"]), 20)
        self.assertEqual(int(resolved["resolved_narrow_regions"]), 5)

    def test_apply_mesh_options_resolves_comsol_like_curvature_and_narrow_regions(self) -> None:
        class _FakeOptionsApi:
            def __init__(self) -> None:
                self.values: dict[str, float] = {}

            def setNumber(self, key: str, value: float) -> None:
                self.values[key] = float(value)

        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.background: int | None = None
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)
                return None

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]
                return None

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value
                return None

            def setAsBackgroundMesh(self, field_id: int) -> None:
                self.background = field_id

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "option": _FakeOptionsApi(),
                "model": type(
                    "FakeModel",
                    (),
                    {
                        "mesh": type("FakeMesh", (), {"field": fake_field_api})(),
                        "getEntities": staticmethod(lambda dim: [(2, 1)] if dim == 2 else []),
                    },
                )(),
            },
        )()

        _apply_mesh_options(
            fake_gmsh,
            hmax=20e-9,
            order=1,
            opts=MeshOptions(
                size_preset="finer",
                curvature_factor=0.4,
                narrow_region_resolution=0.7,
            ),
        )

        self.assertEqual(
            fake_gmsh.option.values["Mesh.MeshSizeFromCurvature"],
            20.0,
        )
        self.assertEqual(fake_gmsh.option.values["Mesh.SmoothRatio"], 1.4)
        self.assertEqual(fake_gmsh.option.values["Mesh.Smoothing"], 5.0)
        self.assertIsNotNone(fake_field_api.background)
        self.assertIn("Threshold", fake_field_api.kinds.values())
        threshold_ids = [
            field_id
            for field_id, kind in fake_field_api.kinds.items()
            if kind == "Threshold"
        ]
        self.assertTrue(
            any(
                fake_field_api.numbers.get((field_id, "SizeMin")) is not None
                and fake_field_api.numbers.get((field_id, "DistMax")) is not None
                and np.isclose(fake_field_api.numbers.get((field_id, "SizeMin")), 1e-9)
                and np.isclose(fake_field_api.numbers.get((field_id, "DistMax")), 5e-9)
                for field_id in threshold_ids
            )
        )

    def test_curvature_factor_field_targets_only_curved_surfaces(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

        fake_field_api = _FakeFieldApi()

        class _FakeModel:
            mesh = type("FakeMesh", (), {"field": fake_field_api})()

            @staticmethod
            def getParametrizationBounds(dim: int, tag: int) -> tuple[list[float], list[float]]:
                return [0.0, 0.0], [1.0, 1.0]

            @staticmethod
            def getCurvature(dim: int, tag: int, coords: list[float]) -> list[float]:
                count = len(coords) // 2
                return ([0.0] * count) if tag == 1 else ([2.0] * count)

        fake_gmsh = type("FakeGmsh", (), {"model": _FakeModel()})()

        field_id = _add_curvature_surface_field(
            fake_gmsh,
            curvature_samples=8,
            hmax=1.0,
            curvature_factor=0.4,
            component_surface_tags={"body": [1, 2]},
        )

        self.assertIsNotNone(field_id)
        distance_ids = [
            field_id
            for field_id, kind in fake_field_api.kinds.items()
            if kind == "Distance"
        ]
        threshold_ids = [
            field_id
            for field_id, kind in fake_field_api.kinds.items()
            if kind == "Threshold"
        ]
        self.assertEqual(len(distance_ids), 1)
        self.assertEqual(fake_field_api.numbers[(distance_ids[0], "SurfacesList")], [2.0])
        self.assertEqual(len(threshold_ids), 1)
        self.assertAlmostEqual(fake_field_api.numbers[(threshold_ids[0], "SizeMin")], 0.2)

    def test_curvature_factor_field_skips_flat_surfaces(self) -> None:
        class _FakeFieldApi:
            def add(self, kind: str) -> int:
                raise AssertionError("flat curvature should not create size fields")

        class _FakeModel:
            mesh = type("FakeMesh", (), {"field": _FakeFieldApi()})()

            @staticmethod
            def getParametrizationBounds(dim: int, tag: int) -> tuple[list[float], list[float]]:
                return [0.0, 0.0], [1.0, 1.0]

            @staticmethod
            def getCurvature(dim: int, tag: int, coords: list[float]) -> list[float]:
                return [0.0] * (len(coords) // 2)

        fake_gmsh = type("FakeGmsh", (), {"model": _FakeModel()})()

        field_id = _add_curvature_surface_field(
            fake_gmsh,
            curvature_samples=8,
            hmax=1.0,
            curvature_factor=0.4,
            component_surface_tags={"body": [1]},
        )

        self.assertIsNone(field_id)

    def test_surface_bbox_ties_are_returned_in_deterministic_order(self) -> None:
        class _FakeModel:
            @staticmethod
            def getEntities(dim: int) -> list[tuple[int, int]]:
                # Deliberately reverse the two equal-bbox surfaces to model
                # the unspecified ordering returned by Gmsh.
                return [(2, 9), (2, 4), (2, 12)] if dim == 2 else []

            @staticmethod
            def getBoundingBox(dim: int, tag: int) -> tuple[float, ...]:
                if dim != 2:
                    raise AssertionError("unexpected entity dimension")
                if tag in (4, 9):
                    return (0.0, 0.0, 0.0, 1.0, 1.0, 1.0)
                return (2.0, 0.0, 0.0, 3.0, 1.0, 1.0)

        fake_gmsh = type("FakeGmsh", (), {"model": _FakeModel()})()

        matched = _match_surfaces_within_bounds(
            fake_gmsh,
            (0.0, 0.0, 0.0),
            (1.0, 1.0, 1.0),
        )

        self.assertEqual(matched, [4, 9])

    def test_entity_distance_field_deduplicates_and_sorts_targets(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self.next_id = 1
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], object] = {}

            def add(self, kind: str) -> int:
                field_id = self.next_id
                self.next_id += 1
                self.kinds[field_id] = kind
                return field_id

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                self.numbers[(field_id, key)] = values

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = value

        field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {"model": type("FakeModel", (), {"mesh": type("FakeMesh", (), {"field": field_api})()})()},
        )()

        field_id = _add_entity_distance_threshold_field(
            fake_gmsh,
            distance_list_key="SurfacesList",
            entity_tags=[9, 4, 9],
            size_min=1.0,
            size_max=2.0,
            dist_min=0.0,
            dist_max=3.0,
        )

        distance_id = next(
            identifier
            for identifier, kind in field_api.kinds.items()
            if kind == "Distance"
        )
        self.assertEqual(field_api.numbers[(distance_id, "SurfacesList")], [4, 9])

    def test_narrow_region_field_adds_component_volume_span_constraint(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

        fake_field_api = _FakeFieldApi()

        class _FakeModel:
            mesh = type("FakeMesh", (), {"field": fake_field_api})()

            @staticmethod
            def getBoundingBox(dim: int, tag: int) -> tuple[float, float, float, float, float, float]:
                if dim == 3 and tag == 11:
                    return (0.0, 0.0, 0.0, 100e-9, 40e-9, 6e-9)
                raise ValueError("unexpected entity")

        fake_gmsh = type("FakeGmsh", (), {"model": _FakeModel()})()

        field_id = _add_narrow_region_field(
            fake_gmsh,
            n_resolve=5,
            hmax=20e-9,
            hmin=0.5e-9,
            component_surface_tags={"body": [1]},
            component_volume_tags={"body": [11]},
        )

        self.assertIsNotNone(field_id)
        constant_ids = [
            field_id
            for field_id, kind in fake_field_api.kinds.items()
            if kind == "Constant"
        ]
        self.assertEqual(len(constant_ids), 1)
        constant_id = constant_ids[0]
        self.assertEqual(fake_field_api.numbers[(constant_id, "VolumesList")], [11.0])
        self.assertAlmostEqual(fake_field_api.numbers[(constant_id, "VIn")], 1.2e-9)
        self.assertAlmostEqual(fake_field_api.numbers[(constant_id, "VOut")], 20e-9)
        self.assertIn("Min", fake_field_api.kinds.values())

    def test_size_field_schema_rejects_missing_required_params(self) -> None:
        with self.assertRaisesRegex(ValueError, "missing required params: DistMax"):
            validate_size_field_config(
                {
                    "kind": "EdgeDistanceThreshold",
                    "params": {
                        "GeometryName": "free_layer",
                        "SizeMin": 0.8e-9,
                        "SizeMax": 3.0e-9,
                        "DistMin": 0.0,
                    },
                }
            )

    def test_edge_distance_threshold_field_uses_curves_without_component_restrict(self) -> None:
        class _FakeOptionsApi:
            def __init__(self) -> None:
                self.values: dict[str, float] = {}

            def setNumber(self, key: str, value: float) -> None:
                self.values[key] = float(value)

        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.background: int | None = None
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

            def setAsBackgroundMesh(self, field_id: int) -> None:
                self.background = field_id

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "option": _FakeOptionsApi(),
                "model": type(
                    "FakeModel",
                    (),
                    {
                        "mesh": type("FakeMesh", (), {"field": fake_field_api})(),
                        "getEntities": staticmethod(lambda dim: []),
                        "getBoundary": staticmethod(lambda _tags, oriented=False: [(1, 11), (1, -12)]),
                    },
                )(),
            },
        )()

        size_field_config = {
            "kind": "EdgeDistanceThreshold",
            "params": {
                "GeometryName": "free_layer",
                "SizeMin": 0.8e-9,
                "SizeMax": 3.0e-9,
                "DistMin": 0.0,
                "DistMax": 5.0e-9,
                "Sampling": 40,
            },
        }
        _apply_mesh_options(
            fake_gmsh,
            hmax=5e-9,
            order=1,
            opts=MeshOptions(size_fields=[size_field_config]),
            component_surface_tags={"free_layer": [7]},
            component_volume_tags={"free_layer": [3]},
        )

        distance_ids = [
            field_id
            for field_id, kind in fake_field_api.kinds.items()
            if kind == "Distance"
        ]
        self.assertEqual(len(distance_ids), 1)
        self.assertEqual(fake_field_api.numbers[(distance_ids[0], "CurvesList")], [11.0, 12.0])
        self.assertNotIn("Restrict", fake_field_api.kinds.values())
        self.assertIsNotNone(fake_field_api.background)
        self.assertEqual(size_field_config["_gmsh_status"], "applied")
        self.assertEqual(size_field_config["_gmsh_field_id"], 2)

    def test_edge_distance_threshold_accepts_geometric_growth_rate(self) -> None:
        class _FakeOptionsApi:
            def __init__(self) -> None:
                self.values: dict[str, float] = {}

            def setNumber(self, key: str, value: float) -> None:
                self.values[key] = float(value)

        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.background: int | None = None
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

            def setAsBackgroundMesh(self, field_id: int) -> None:
                self.background = field_id

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "option": _FakeOptionsApi(),
                "model": type(
                    "FakeModel",
                    (),
                    {
                        "mesh": type("FakeMesh", (), {"field": fake_field_api})(),
                        "getEntities": staticmethod(lambda dim: []),
                        "getBoundary": staticmethod(lambda _tags, oriented=False: [(1, 11), (1, -12)]),
                    },
                )(),
            },
        )()

        _apply_mesh_options(
            fake_gmsh,
            hmax=5e-9,
            order=1,
            opts=MeshOptions(
                size_fields=[
                    {
                        "kind": "EdgeDistanceThreshold",
                        "params": {
                            "GeometryName": "free_layer",
                            "SizeMin": 0.8e-9,
                            "SizeMax": 3.0e-9,
                            "DistMin": 0.0,
                            "DistMax": 5.0e-9,
                            "Sampling": 40,
                            "Grading": "geometric",
                            "GrowthRate": 1.42,
                        },
                    }
                ]
            ),
            component_surface_tags={"free_layer": [7]},
            component_volume_tags={"free_layer": [3]},
        )

        self.assertIn("MathEval", fake_field_api.kinds.values())
        self.assertNotIn("Threshold", fake_field_api.kinds.values())
        math_ids = [
            field_id
            for field_id, kind in fake_field_api.kinds.items()
            if kind == "MathEval"
        ]
        self.assertIn("1.42", fake_field_api.strings[(math_ids[0], "F")])

    def test_corner_distance_threshold_field_uses_curve_endpoints_without_component_restrict(self) -> None:
        class _FakeOptionsApi:
            def __init__(self) -> None:
                self.values: dict[str, float] = {}

            def setNumber(self, key: str, value: float) -> None:
                self.values[key] = float(value)

        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.background: int | None = None
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

            def setAsBackgroundMesh(self, field_id: int) -> None:
                self.background = field_id

        def _boundary(tags: object, oriented: bool = False) -> list[tuple[int, int]]:
            dim, tag = tags[0]
            if dim == 2 and tag == 7:
                return [(1, 11), (1, -12)]
            if dim == 1 and abs(tag) == 11:
                return [(0, 101), (0, -102)]
            if dim == 1 and abs(tag) == 12:
                return [(0, 102), (0, 103)]
            return []

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "option": _FakeOptionsApi(),
                "model": type(
                    "FakeModel",
                    (),
                    {
                        "mesh": type("FakeMesh", (), {"field": fake_field_api})(),
                        "getEntities": staticmethod(lambda dim: []),
                        "getBoundary": staticmethod(_boundary),
                    },
                )(),
            },
        )()

        size_field_config = {
            "kind": "CornerDistanceThreshold",
            "params": {
                "GeometryName": "free_layer",
                "SizeMin": 0.8e-9,
                "SizeMax": 3.0e-9,
                "DistMin": 0.0,
                "DistMax": 5.0e-9,
                "Sampling": 20,
                "Grading": "geometric",
                "GrowthRate": 1.42,
            },
        }
        _apply_mesh_options(
            fake_gmsh,
            hmax=5e-9,
            order=1,
            opts=MeshOptions(size_fields=[size_field_config]),
            component_surface_tags={"free_layer": [7]},
            component_volume_tags={"free_layer": [3]},
        )

        distance_ids = [
            field_id
            for field_id, kind in fake_field_api.kinds.items()
            if kind == "Distance"
        ]
        self.assertEqual(len(distance_ids), 1)
        self.assertEqual(
            fake_field_api.numbers[(distance_ids[0], "PointsList")],
            [101.0, 102.0, 103.0],
        )
        self.assertIn("MathEval", fake_field_api.kinds.values())
        self.assertNotIn("Threshold", fake_field_api.kinds.values())
        math_ids = [
            field_id
            for field_id, kind in fake_field_api.kinds.items()
            if kind == "MathEval"
        ]
        math_expr = fake_field_api.strings[(math_ids[0], "F")]
        self.assertIn("exp(", math_expr)
        self.assertIn("log(1.42)", math_expr)
        self.assertNotIn("Restrict", fake_field_api.kinds.values())
        self.assertIsNotNone(fake_field_api.background)
        self.assertEqual(size_field_config["_gmsh_status"], "applied")
        self.assertEqual(size_field_config["_gmsh_field_id"], 2)

    def test_axis_aligned_box_geometric_field_uses_growth_rate(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.kinds: dict[int, str] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": fake_field_api})()},
                )(),
            },
        )()

        field_id = _add_axis_aligned_box_distance_threshold_field(
            fake_gmsh,
            bounds_min=(-1.0, -1.0, -1.0),
            bounds_max=(1.0, 1.0, 1.0),
            size_min=2.0,
            size_max=20.0,
            dist_min=0.0,
            dist_max=8.0,
            grading="geometric",
            growth_rate=1.45,
        )

        self.assertIsNotNone(field_id)
        expr = fake_field_api.strings[(field_id, "F")]
        self.assertIn("log(20 / 2)", expr)
        self.assertIn("log(1.45)", expr)

    def test_axis_aligned_box_airbox_boundary_ramp_uses_per_face_clearance(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self.next_id = 0
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                self.next_id += 1
                return self.next_id

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": fake_field_api})()},
                )(),
            },
        )()

        field_id = _add_axis_aligned_box_distance_threshold_field(
            fake_gmsh,
            bounds_min=(-1.0, -1.0, -0.5),
            bounds_max=(1.0, 1.0, 0.5),
            airbox_bounds_min=(-3.0, -2.0, -1.5),
            airbox_bounds_max=(3.0, 2.0, 1.5),
            size_min=2.0,
            size_max=20.0,
            dist_min=0.25,
            dist_max=2.0,
        )

        self.assertIsNotNone(field_id)
        expr = fake_field_api.strings[(field_id, "F")]
        self.assertNotIn("Sqrt(", expr)
        self.assertIn("Max((-1) - x, 0)", expr)
        self.assertIn("Max(x - (1), 0)", expr)
        self.assertIn("Max((-0.5) - z, 0)", expr)
        self.assertIn("/ 1.75", expr)
        self.assertIn("/ 0.75", expr)

    def test_axis_aligned_box_airbox_boundary_ramp_wraps_negative_constants(self) -> None:
        class _FakeFieldApi:
            def __init__(self) -> None:
                self.next_id = 0
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                self.next_id += 1
                return self.next_id

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "model": type(
                    "FakeModel",
                    (),
                    {"mesh": type("FakeMesh", (), {"field": fake_field_api})()},
                )(),
            },
        )()

        field_id = _add_axis_aligned_box_distance_threshold_field(
            fake_gmsh,
            bounds_min=(-1.0, -1.0, -0.5),
            bounds_max=(-0.25, 1.0, -0.1),
            airbox_bounds_min=(-3.0, -2.0, -1.5),
            airbox_bounds_max=(3.0, 2.0, 1.5),
            size_min=2.0,
            size_max=20.0,
            dist_min=0.25,
            dist_max=2.0,
        )

        self.assertIsNotNone(field_id)
        expr = fake_field_api.strings[(field_id, "F")]
        self.assertNotIn(" - -", expr)
        self.assertIn("x - (-0.25)", expr)
        self.assertIn("z - (-0.10000000000000001)", expr)

    def test_component_restricted_matheval_fields_wrap_negative_constants(self) -> None:
        class _FakeOptionsApi:
            def setNumber(self, _key: str, _value: float) -> None:
                return None

        class _FakeFieldApi:
            def __init__(self) -> None:
                self._next = 1
                self.background: int | None = None
                self.kinds: dict[int, str] = {}
                self.numbers: dict[tuple[int, str], float | list[float]] = {}
                self.strings: dict[tuple[int, str], str] = {}

            def add(self, kind: str) -> int:
                current = self._next
                self._next += 1
                self.kinds[current] = kind
                return current

            def setNumber(self, field_id: int, key: str, value: float) -> None:
                self.numbers[(field_id, key)] = float(value)

            def setNumbers(self, field_id: int, key: str, values: object) -> None:
                if isinstance(values, list):
                    self.numbers[(field_id, key)] = [float(v) for v in values]

            def setString(self, field_id: int, key: str, value: str) -> None:
                self.strings[(field_id, key)] = value

            def setAsBackgroundMesh(self, field_id: int) -> None:
                self.background = field_id

        fake_field_api = _FakeFieldApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {
                "option": _FakeOptionsApi(),
                "model": type(
                    "FakeModel",
                    (),
                    {
                        "mesh": type("FakeMesh", (), {"field": fake_field_api})(),
                        "getEntities": staticmethod(lambda dim: []),
                    },
                )(),
            },
        )()

        _apply_mesh_options(
            fake_gmsh,
            hmax=10.0,
            order=1,
            opts=MeshOptions(
                size_fields=[
                    {
                        "kind": "ComponentRestrictedRectangularPerimeter",
                        "params": {
                            "GeometryName": "ring",
                            "VIn": 1.0,
                            "Extent": 0.2,
                            "Mode": "edge",
                            "AxisA": 0,
                            "AxisB": 2,
                            "XMin": -0.5,
                            "XMax": -0.1,
                            "YMin": -0.2,
                            "YMax": 0.2,
                            "ZMin": -0.4,
                            "ZMax": -0.05,
                        },
                    },
                    {
                        "kind": "ComponentRestrictedGradedBox",
                        "params": {
                            "GeometryName": "ring",
                            "VIn": 1.0,
                            "VOut": 10.0,
                            "TransitionDistance": 2.0,
                            "Size": [0.5, 0.5, 0.5],
                            "Center": [-0.25, -0.5, -0.75],
                        },
                    },
                    {
                        "kind": "ComponentRestrictedGradedCylinder",
                        "params": {
                            "GeometryName": "ring",
                            "VIn": 1.0,
                            "VOut": 10.0,
                            "TransitionDistance": 2.0,
                            "Radius": 0.25,
                            "Height": 1.0,
                            "Center": [-0.25, -0.5, -0.75],
                            "Axis": [-1.0, 0.0, 1.0],
                        },
                    },
                    {
                        "kind": "ComponentRestrictedGradedSphere",
                        "params": {
                            "GeometryName": "ring",
                            "VIn": 1.0,
                            "VOut": 10.0,
                            "TransitionDistance": 2.0,
                            "Radius": 0.25,
                            "Center": [-0.25, -0.5, -0.75],
                        },
                    },
                ]
            ),
            component_volume_tags={"ring": [3]},
        )

        expressions = [
            value
            for (field_id, key), value in fake_field_api.strings.items()
            if fake_field_api.kinds[field_id] == "MathEval" and key == "F"
        ]
        self.assertGreaterEqual(len(expressions), 4)
        for expr in expressions:
            self.assertNotIn(" - -", expr)
        self.assertTrue(any("x - (-0.25)" in expr for expr in expressions))
        self.assertTrue(any("z - (-0.75)" in expr for expr in expressions))

    def test_curvature_refinement_is_finer_than_far_field_airbox(self) -> None:
        try:
            mesh = generate_cylinder_mesh(
                radius=20e-9,
                height=8e-9,
                hmax=20e-9,
                order=1,
                airbox=AirboxOptions(
                    size=(120e-9, 120e-9, 80e-9),
                    center=(0.0, 0.0, 0.0),
                    maximum_element_size=45e-9,
                    minimum_element_size=8e-9,
                    grading_ratio=1.25,
                    grading_mode="geometric",
                ),
                options=MeshOptions(
                    algorithm_2d=6,
                    algorithm_3d=ALGO_3D_HXT,
                    size_from_curvature=32,
                    growth_rate=1.25,
                    compute_quality=False,
                ),
            )
        except ImportError as exc:
            self.skipTest(f"gmsh not available: {exc}")

        tetra = np.asarray(mesh.nodes[mesh.elements], dtype=np.float64)
        centroids = tetra.mean(axis=1)
        radial = np.sqrt(centroids[:, 0] ** 2 + centroids[:, 1] ** 2)
        edge_pairs = ((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3))
        mean_edge = np.mean(
            np.stack(
                [
                    np.linalg.norm(tetra[:, start] - tetra[:, end], axis=1)
                    for start, end in edge_pairs
                ],
                axis=1,
            ),
            axis=1,
        )

        near_curvature = (
            (radial >= 18e-9)
            & (radial <= 32e-9)
            & (np.abs(centroids[:, 2]) <= 12e-9)
        )
        far_airbox = (radial >= 45e-9) | (np.abs(centroids[:, 2]) >= 22e-9)

        self.assertGreater(np.count_nonzero(near_curvature), 20)
        self.assertGreater(np.count_nonzero(far_airbox), 20)
        self.assertLess(
            float(np.percentile(mean_edge[near_curvature], 75)),
            float(np.percentile(mean_edge[far_airbox], 25)),
        )

    def test_arch_waveguide_generates_fem_mesh(self) -> None:
        try:
            mesh = generate_mesh(
                fm.ArchWaveguide(
                    length=100e-9,
                    width=40e-9,
                    height=5e-9,
                    arch_height=20e-9,
                    z0=-10e-9,
                ),
                hmax=20e-9,
                options=MeshOptions(
                    compute_quality=False,
                    per_element_quality=False,
                ),
            )
        except ImportError as exc:
            self.skipTest(f"gmsh not available: {exc}")

        self.assertGreater(mesh.n_nodes, 0)
        self.assertGreater(mesh.n_elements, 0)

    def test_arch_waveguide_stl_classification_preserves_physical_faces(self) -> None:
        if not _has_trimesh:
            self.skipTest("trimesh not available")
        try:
            import gmsh
        except ImportError as exc:
            self.skipTest(f"gmsh not available: {exc}")

        geometry = fm.ArchWaveguide(
            length=2.5e-6,
            width=1.0e-6,
            height=20e-9,
            arch_height=0.0,
            z0=-25e-9,
            name="arch_waveguide_geom",
        )
        surface = _geometry_to_trimesh(
            geometry,
            _import_trimesh(),
            through_thickness_elements=1,
            through_thickness_distribution="fixed",
        )

        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "arch_waveguide.stl"
            surface.export(path, file_type="stl_ascii")

            gmsh.initialize()
            gmsh.option.setNumber("General.Terminal", 0)
            try:
                gmsh.model.add("arch_waveguide_classification")
                volumes, surfaces = _build_stl_volume_model_for_component(
                    gmsh,
                    path,
                )
            finally:
                gmsh.finalize()

        self.assertEqual(len(volumes), 1)
        self.assertEqual(len(surfaces), 6)

    def test_arch_waveguide_surface_preview_uses_trimesh(self) -> None:
        if not _has_trimesh:
            self.skipTest("trimesh not available")

        geometry = fm.ArchWaveguide(
            length=100e-9,
            width=40e-9,
            height=10e-9,
            arch_height=20e-9,
            z0=-5e-9,
        )
        surface = _geometry_to_trimesh(geometry, _import_trimesh())
        payload = build_surface_preview_payload(geometry)

        self.assertIsNotNone(payload)
        assert payload is not None
        nodes = np.asarray(payload["nodes"], dtype=np.float64)
        self.assertTrue(surface.is_watertight)
        self.assertTrue(surface.is_winding_consistent)
        self.assertGreater(nodes.shape[0], 0)
        self.assertGreater(len(payload["facet_types"]), 0)
        self.assertEqual(set(payload["facet_types"]), {"tri3"})
        self.assertAlmostEqual(float(nodes[:, 0].min()), -50e-9)
        self.assertAlmostEqual(float(nodes[:, 0].max()), 50e-9)
        self.assertAlmostEqual(float(nodes[:, 2].min()), -10e-9)
        self.assertAlmostEqual(float(nodes[:, 2].max()), 20e-9)

    def test_arch_waveguide_layered_surface_respects_through_thickness_elements(self) -> None:
        if not _has_trimesh:
            self.skipTest("trimesh not available")

        geometry = fm.ArchWaveguide(
            length=100e-9,
            width=40e-9,
            height=10e-9,
            arch_height=20e-9,
            z0=-5e-9,
        )

        surface = _geometry_to_trimesh(
            geometry,
            _import_trimesh(),
            through_thickness_elements=3,
        )
        vertices = np.asarray(surface.vertices, dtype=np.float64)
        left_section = vertices[
            np.isclose(vertices[:, 0], vertices[:, 0].min(), rtol=0.0, atol=1e-18)
        ]
        z_levels = np.unique(np.round(left_section[:, 2], decimals=18))

        self.assertTrue(surface.is_watertight)
        self.assertTrue(surface.is_winding_consistent)
        self.assertEqual(len(z_levels), 4)

    def test_arch_waveguide_is_sweepable_thin_ribbon(self) -> None:
        result = classify_sweepability(
            fm.ArchWaveguide(
                length=100e-9,
                width=40e-9,
                height=2e-9,
                arch_height=20e-9,
            )
        )

        self.assertTrue(result.sweepable)
        self.assertEqual(result.thin_axis, 2)
        self.assertAlmostEqual(result.thickness, 2e-9)

    def test_arbitrary_axis_cylinder_is_not_classified_as_z_sweep(self) -> None:
        result = classify_sweepability(
            fm.Cylinder(radius=20e-9, height=2e-9, axis=(1.0, 1.0, 0.0))
        )

        self.assertFalse(result.sweepable)
        self.assertIn("OCC free-tetrahedral", result.reason)

    def test_arch_waveguide_shared_domain_rejects_unqualified_mixed_route(self) -> None:
        with patch(
            "fullmag.meshing.asset_pipeline.generate_shared_domain_mesh_from_components"
        ) as generator:
            with self.assertRaisesRegex(
                ValueError,
                "qualified mixed shared-domain route rejects: exactly one Box geometry",
            ):
                realize_fem_domain_mesh_asset_from_components_with_report(
                [
                    fm.ArchWaveguide(
                        length=100e-9,
                        width=40e-9,
                        height=10e-9,
                        arch_height=20e-9,
                    )
                ],
                fm.FEM(order=1, hmax=20e-9),
                study_universe={
                    "mode": "manual",
                    "size": [200e-9, 100e-9, 80e-9],
                    "center": [0.0, 0.0, 10e-9],
                    "airbox_hmax": 80e-9,
                },
                mesh_workflow={
                    "mesh_options": {
                        "mesh_strategy": "swept_prism",
                        "through_thickness_elements": 1,
                    }
                },
            )
        generator.assert_not_called()

    def test_meshdata_to_ir_has_canonical_shape(self) -> None:
        mesh = self._unit_tet_mesh()

        mesh_ir = mesh.to_ir("unit_tet")

        self.assertEqual(mesh_ir["mesh_name"], "unit_tet")
        self.assertEqual(len(mesh_ir["nodes"]), 4)
        self.assertNotIn("elements", mesh_ir)
        self.assertNotIn("boundary_faces", mesh_ir)
        self.assertEqual(mesh_ir["cells"]["types"], ["tet4"])
        self.assertEqual(mesh_ir["cells"]["offsets"], [0, 4])
        self.assertEqual(mesh_ir["facets"]["types"], ["tri3"])
        self.assertEqual(mesh_ir["facets"]["roles"], ["exterior"])
        self.assertEqual(mesh_ir["boundary_markers"], [7])
        if fullmag_core.validate_mesh_ir(mesh_ir) is not None:
            self.assertTrue(fullmag_core.validate_mesh_ir(mesh_ir))

    def test_meshdata_to_ir_does_not_infer_axis_aligned_periodic_pairs(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 0.0, 1.0],
                    [1.0, 1.0, 1.0],
                    [0.0, 1.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 3, 4],
                    [1, 2, 3, 6],
                    [1, 3, 4, 6],
                    [1, 4, 5, 6],
                    [3, 4, 6, 7],
                ],
                dtype=np.int32,
            ),
            element_markers=np.ones((5,), dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 3, 7], [0, 4, 7],
                    [1, 2, 6], [1, 5, 6],
                    [0, 1, 5], [0, 4, 5],
                    [3, 2, 6], [3, 7, 6],
                    [0, 1, 2], [0, 3, 2],
                    [4, 5, 6], [4, 7, 6],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.full((12,), 99, dtype=np.int32),
        )

        mesh_ir = mesh.to_ir("cube")

        self.assertNotIn("periodic_boundary_pairs", mesh_ir)
        self.assertNotIn("periodic_node_pairs", mesh_ir)

    def test_meshdata_to_ir_preserves_explicit_periodic_pairs(self) -> None:
        mesh = self._unit_tet_mesh()
        explicit_mesh = MeshData.from_legacy_tet4(
            nodes=mesh.nodes,
            elements=mesh.elements,
            element_markers=mesh.element_markers,
            boundary_faces=mesh.boundary_faces,
            boundary_markers=mesh.boundary_markers,
            periodic_boundary_pairs=[
                {
                    "pair_id": "x_faces",
                    "marker_a": 21,
                    "marker_b": 22,
                    "translation": [1.0, 0.0, 0.0],
                }
            ],
            periodic_node_pairs=[
                {
                    "pair_id": "x_faces",
                    "node_a": 0,
                    "node_b": 1,
                }
            ],
        )

        mesh_ir = explicit_mesh.to_ir("periodic_unit_tet")

        self.assertEqual(mesh_ir["periodic_boundary_pairs"], explicit_mesh.periodic_boundary_pairs)
        self.assertEqual(mesh_ir["periodic_node_pairs"], explicit_mesh.periodic_node_pairs)

    def test_axis_aligned_periodic_pair_inference_includes_translation_and_tolerance(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [2.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [2.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [2.0, 0.0, 1.0],
                    [0.0, 1.0, 1.0],
                    [2.0, 1.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 4],
                    [1, 3, 2, 7],
                    [1, 2, 4, 7],
                    [1, 4, 5, 7],
                    [2, 4, 6, 7],
                ],
                dtype=np.int32,
            ),
            element_markers=np.ones((5,), dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 2, 6],
                    [0, 4, 6],
                    [1, 3, 7],
                    [1, 5, 7],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 11, 11], dtype=np.int32),
        )

        boundary_pairs, node_pairs = _infer_axis_aligned_periodic_pairs(mesh)

        self.assertEqual(
            {pair["pair_id"]: pair for pair in boundary_pairs},
            {
                "x_faces": {
                    "pair_id": "x_faces",
                    "marker_a": 10,
                    "marker_b": 11,
                    "axis_hint": "x",
                    "translation": [2.0, 0.0, 0.0],
                    "tolerance_m": 2.0e-6,
                },
                "y_faces": {
                    "pair_id": "y_faces",
                    "marker_a": 10,
                    "marker_b": 11,
                    "axis_hint": "y",
                    "translation": [0.0, 1.0, 0.0],
                    "tolerance_m": 2.0e-6,
                },
                "z_faces": {
                    "pair_id": "z_faces",
                    "marker_a": 10,
                    "marker_b": 11,
                    "axis_hint": "z",
                    "translation": [0.0, 0.0, 1.0],
                    "tolerance_m": 2.0e-6,
                },
            },
        )
        self.assertEqual(
            {(pair["pair_id"], pair["node_a"], pair["node_b"]) for pair in node_pairs},
            {
                ("x_faces", 0, 1),
                ("x_faces", 2, 3),
                ("x_faces", 4, 5),
                ("x_faces", 6, 7),
                ("y_faces", 0, 2),
                ("y_faces", 1, 3),
                ("y_faces", 4, 6),
                ("y_faces", 5, 7),
                ("z_faces", 0, 4),
                ("z_faces", 1, 5),
                ("z_faces", 2, 6),
                ("z_faces", 3, 7),
            },
        )

    def test_add_air_box_is_deprecated(self) -> None:
        with self.assertWarns(DeprecationWarning):
            with self.assertRaises(ValueError):
                fm.meshing.add_air_box(fm.Box(1e-9, 1e-9, 1e-9), hmax=1e-9, factor=1.0)

    def test_extract_gmsh_connectivity_supports_typed_mixed_and_rejects_higher_order(self) -> None:
        class _FakeMeshApi:
            @staticmethod
            def getElementProperties(element_type: int) -> tuple[str, int, int, int, list[float], int]:
                properties = {
                    3: ("Quadrilateral 4", 2, 1, 4, [], 4),
                    4: ("Tetrahedron 4", 3, 1, 4, [], 4),
                    5: ("Hexahedron 8", 3, 1, 8, [], 8),
                    6: ("Prism 6", 3, 1, 6, [], 6),
                    7: ("Pyramid 5", 3, 1, 5, [], 5),
                    11: ("Tetrahedron 10", 3, 2, 10, [], 4),
                    2: ("Triangle 3", 2, 1, 3, [], 3),
                }
                if element_type in properties:
                    return properties[element_type]
                raise AssertionError(f"unexpected element type {element_type}")

        class _FakeModel:
            mesh = _FakeMeshApi()

        class _FakeGmsh:
            model = _FakeModel()

        node_index = {tag: tag - 1 for tag in range(1, 17)}
        for element_type, arity in ((6, 6), (5, 8), (7, 5)):
            blocks = (
                [element_type],
                [np.asarray([1], dtype=np.int32)],
                [np.arange(1, arity + 1, dtype=np.int32)],
            )
            with self.assertRaisesRegex(
                ValueError,
                "tet4-only compatibility extraction",
            ):
                _extract_gmsh_connectivity(
                    _FakeGmsh(), blocks, node_index, nodes_per_element=4
                )

        mixed_types, mixed_offsets, mixed_nodes = _extract_gmsh_typed_connectivity(
            _FakeGmsh(),
            (
                [6, 7, 4],
                [np.asarray([1]), np.asarray([2]), np.asarray([3])],
                [np.arange(1, 7), np.arange(7, 12), np.arange(12, 16)],
            ),
            node_index,
            dimension=3,
        )
        self.assertEqual(mixed_types, ["prism6", "pyramid5", "tet4"])
        np.testing.assert_array_equal(mixed_offsets, np.asarray([0, 6, 11, 15]))
        np.testing.assert_array_equal(mixed_nodes, np.arange(15, dtype=np.int32))

        with self.assertRaisesRegex(
            UnsupportedGmshElementError,
            r"type 11.*dimension=3.*order=2.*arity=10",
        ):
            _extract_gmsh_typed_connectivity(
                _FakeGmsh(),
                ([11], [np.asarray([1])], [np.arange(1, 11)]),
                node_index,
                dimension=3,
            )

        with self.assertRaisesRegex(ValueError, "tri3-only compatibility extraction"):
            _extract_gmsh_connectivity(
                _FakeGmsh(),
                ([3], [np.asarray([1], dtype=np.int32)], [np.arange(1, 5, dtype=np.int32)]),
                node_index,
                nodes_per_element=3,
            )

        tet4 = _extract_gmsh_connectivity(
            _FakeGmsh(),
            ([4], [np.asarray([1], dtype=np.int32)], [np.arange(1, 5, dtype=np.int32)]),
            node_index,
            nodes_per_element=4,
        )
        tri3 = _extract_gmsh_connectivity(
            _FakeGmsh(),
            ([2], [np.asarray([1], dtype=np.int32)], [np.arange(1, 4, dtype=np.int32)]),
            node_index,
            nodes_per_element=3,
        )
        np.testing.assert_array_equal(tet4, np.asarray([[0, 1, 2, 3]], dtype=np.int32))
        np.testing.assert_array_equal(tri3, np.asarray([[0, 1, 2]], dtype=np.int32))

    def test_derive_facet_roles_allows_only_declared_provisional_same_region_interface(self) -> None:
        topology = {
            "cell_types": ["tet4", "tet4"],
            "cell_offsets": [0, 4, 8],
            "cell_nodes": [0, 1, 2, 3, 0, 2, 1, 4],
            "element_markers": [0, 0],
            "facet_offsets": [0, 3],
            "facet_nodes": [0, 1, 2],
            "boundary_markers": [10],
        }

        with self.assertRaisesRegex(ValueError, r"adjacency \[0, 0\]"):
            _derive_facet_roles(**topology)

        self.assertEqual(
            _derive_facet_roles(
                **topology,
                provisional_interface_markers={10},
            ),
            ["material_interface"],
        )

        physical_group_topology = dict(topology)
        physical_group_topology["element_markers"] = [1, 1]
        self.assertEqual(
            _derive_facet_roles(
                **physical_group_topology,
                provisional_interface_markers={10},
            ),
            ["material_interface"],
        )

        with self.assertRaisesRegex(ValueError, r"adjacency \[0, 0\]"):
            _derive_facet_roles(
                **topology,
                provisional_interface_markers={11},
            )

    def test_derive_facet_roles_rejects_declared_provisional_quad_between_prisms(self) -> None:
        with self.assertRaisesRegex(ValueError, r"adjacency \[0, 0\]"):
            _derive_facet_roles(
                cell_types=["prism6", "prism6"],
                cell_offsets=[0, 6, 12],
                cell_nodes=[0, 1, 2, 3, 4, 5, 0, 1, 6, 3, 4, 7],
                element_markers=[0, 0],
                facet_offsets=[0, 4],
                facet_nodes=[0, 3, 4, 1],
                boundary_markers=[10],
                provisional_interface_markers={10},
            )

    def test_certify_extracted_periodic_mesh_rejects_missing_mirrored_face(self) -> None:
        nodes = np.asarray(
            [
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 1.0],
                [0.0, 1.0, 1.0],
                [1.0, 1.0, 1.0],
            ],
            dtype=np.float64,
        )
        elements = np.asarray([[0, 1, 2, 4]], dtype=np.int32)
        faces = np.asarray(
            [
                [0, 2, 4],
                [1, 5, 3],
                [0, 1, 4],
                [2, 6, 3],
            ],
            dtype=np.int32,
        )
        markers = np.asarray([101, 102, 201, 202], dtype=np.int32)
        pairs = [
            {
                "pair_id": "x_faces",
                "marker_a": 101,
                "marker_b": 102,
                "translation": [1.0, 0.0, 0.0],
                "tolerance_m": 1.0e-12,
            },
            {
                "pair_id": "y_faces",
                "marker_a": 201,
                "marker_b": 202,
                "translation": [0.0, 1.0, 0.0],
                "tolerance_m": 1.0e-12,
            },
        ]
        node_pairs = [
            {"pair_id": "x_faces", "node_a": 0, "node_b": 1},
            {"pair_id": "x_faces", "node_a": 2, "node_b": 3},
            {"pair_id": "x_faces", "node_a": 4, "node_b": 5},
            {"pair_id": "x_faces", "node_a": 6, "node_b": 7},
            {"pair_id": "y_faces", "node_a": 0, "node_b": 2},
            {"pair_id": "y_faces", "node_a": 1, "node_b": 3},
            {"pair_id": "y_faces", "node_a": 4, "node_b": 6},
            {"pair_id": "y_faces", "node_a": 5, "node_b": 7},
        ]

        certificate = certify_extracted_periodic_mesh(
            nodes,
            faces,
            markers,
            pairs,
            node_pairs,
        )
        self.assertEqual(certificate["schema_version"], "periodic_mesh_certificate.v6")
        self.assertEqual(certificate["axis_pair_count"], 2)
        self.assertTrue(certificate["corner_edge_cycle_unique"])

        with self.assertRaisesRegex(ValueError, "face bijection"):
            certify_extracted_periodic_mesh(
                nodes,
                faces[:-1],
                markers[:-1],
                pairs,
                node_pairs,
            )

        mesh = MeshData.from_legacy_tet4(
            nodes=nodes,
            elements=elements,
            element_markers=np.ones(elements.shape[0], dtype=np.int32),
            boundary_faces=faces,
            boundary_markers=markers,
            periodic_boundary_pairs=pairs,
            periodic_node_pairs=node_pairs,
            periodic_mesh_certificate=certificate,
        )
        self.assertEqual(mesh.periodic_mesh_certificate, certificate)
        self.assertEqual(mesh.to_ir("mirrored")["periodic_mesh_certificate"], certificate)

        from fullmag.meshing._gmsh_occ import _scale_periodic_boundary_pairs
        from fullmag.meshing._gmsh_swept import _recertify_scaled_periodic_mesh

        si_pairs = _scale_periodic_boundary_pairs(pairs, scale=1.0e6)
        si_mesh = MeshData.from_legacy_tet4(
            nodes=nodes / 1.0e6,
            elements=elements,
            element_markers=np.ones(elements.shape[0], dtype=np.int32),
            boundary_faces=faces,
            boundary_markers=markers,
            periodic_boundary_pairs=si_pairs,
            periodic_node_pairs=node_pairs,
            periodic_mesh_certificate=certificate,
        )
        original_si_mesh = si_mesh
        si_mesh = _recertify_scaled_periodic_mesh(si_mesh)
        self.assertEqual(original_si_mesh.periodic_mesh_certificate, certificate)
        expected_si_certificate = certify_extracted_periodic_mesh(
            nodes / 1.0e6, faces, markers, si_pairs, node_pairs,
        )
        self.assertEqual(si_mesh.periodic_mesh_certificate, expected_si_certificate)
        self.assertNotEqual(
            si_mesh.periodic_mesh_certificate["topology_fingerprint"],
            certificate["topology_fingerprint"],
        )
        self.assertEqual(mesh.periodic_mesh_certificate, certificate)
        si_mesh.periodic_boundary_pairs[0]["translation"] = [2.0e-6, 0.0, 0.0]
        with self.assertRaisesRegex(ValueError, "translation residual"):
            _recertify_scaled_periodic_mesh(si_mesh)
        self.assertEqual(si_mesh.periodic_mesh_certificate, expected_si_certificate)

        with tempfile.TemporaryDirectory() as tmp_dir:
            json_path = Path(tmp_dir) / "mirrored.json"
            npz_path = Path(tmp_dir) / "mirrored.npz"
            mesh.save(json_path)
            mesh.save(npz_path)
            self.assertEqual(MeshData.load(json_path).periodic_mesh_certificate, certificate)
            self.assertEqual(MeshData.load(npz_path).periodic_mesh_certificate, certificate)

    def test_create_occ_geometry_supports_csg_and_translate(self) -> None:
        class _FakeOccApi:
            def __init__(self) -> None:
                self._next = 1
                self.translations: list[tuple[tuple[tuple[int, int], ...], float, float, float]] = []

            def _tag(self) -> int:
                tag = self._next
                self._next += 1
                return tag

            def addBox(self, *_args: object) -> int:
                return self._tag()

            def addCylinder(self, *_args: object) -> int:
                return self._tag()

            def addSphere(self, *_args: object) -> int:
                return self._tag()

            def dilate(self, *_args: object) -> None:
                return None

            def cut(
                self,
                _base: list[tuple[int, int]],
                _tool: list[tuple[int, int]],
            ) -> tuple[list[tuple[int, int]], list[object]]:
                return ([(3, self._tag())], [])

            def fuse(
                self,
                _a: list[tuple[int, int]],
                _b: list[tuple[int, int]],
            ) -> tuple[list[tuple[int, int]], list[object]]:
                return ([(3, self._tag())], [])

            def intersect(
                self,
                _a: list[tuple[int, int]],
                _b: list[tuple[int, int]],
            ) -> tuple[list[tuple[int, int]], list[object]]:
                return ([(3, self._tag())], [])

            def translate(
                self,
                tags: list[tuple[int, int]],
                ox: float,
                oy: float,
                oz: float,
            ) -> None:
                self.translations.append((tuple(tags), ox, oy, oz))

            def importShapes(self, _source: str) -> list[tuple[int, int]]:
                return [(3, self._tag())]

        fake_occ = _FakeOccApi()
        fake_gmsh = type(
            "FakeGmsh",
            (),
            {"model": type("FakeModel", (), {"occ": fake_occ})()},
        )()

        geometry = (fm.Box(2.0, 2.0, 2.0) - fm.Cylinder(0.5, 2.0)).translate((1.0, 0.0, 0.0))
        tags = _create_occ_geometry(fake_gmsh, geometry)

        self.assertTrue(tags)
        self.assertEqual(tags[0][0], 3)
        self.assertTrue(fake_occ.translations)

    def test_create_occ_geometry_rejects_non_cad_imported_geometry(self) -> None:
        class _FakeOccApi:
            pass

        fake_gmsh = type(
            "FakeGmsh",
            (),
            {"model": type("FakeModel", (), {"occ": _FakeOccApi()})()},
        )()
        imported = fm.ImportedGeometry(source="shape.stl")

        with self.assertRaisesRegex(TypeError, "STEP/IGES/BREP"):
            _create_occ_geometry(fake_gmsh, imported)

    def test_validate_mesh_reports_basic_quality(self) -> None:
        mesh = self._unit_tet_mesh()

        report = validate_mesh(mesh)

        self.assertTrue(report.is_valid)
        self.assertEqual(report.n_inverted, 0)
        self.assertGreater(report.min_volume, 0.0)

    def test_box_voxelization_fills_domain(self) -> None:
        voxels = voxelize_geometry(fm.Box(size=(10.0, 6.0, 4.0)), (2.0, 2.0, 2.0))

        self.assertIsInstance(voxels, VoxelMaskData)
        self.assertEqual(voxels.shape, (2, 3, 5))
        self.assertEqual(voxels.active_cell_count, 30)
        self.assertAlmostEqual(voxels.active_fraction, 1.0)

    def test_cylinder_voxelization_creates_partial_mask(self) -> None:
        voxels = voxelize_geometry(fm.Cylinder(radius=3.0, height=6.0), (1.0, 1.0, 1.0))

        self.assertEqual(voxels.shape[0], 6)
        self.assertGreater(voxels.active_cell_count, 0)
        self.assertLess(voxels.active_fraction, 1.0)

    def test_axis_aligned_cylinder_voxel_box_follows_its_axis(self) -> None:
        ring = fm.Difference(
            base=fm.Cylinder(radius=3.0, height=2.0, axis=(1.0, 0.0, 0.0)),
            tool=fm.Cylinder(radius=1.0, height=2.0, axis=(1.0, 0.0, 0.0)),
        )

        voxels = voxelize_geometry(ring, (1.0, 1.0, 1.0))

        self.assertEqual(voxels.shape, (6, 6, 2))
        self.assertEqual(voxels.origin, (-1.0, -3.0, -3.0))
        # The full annulus, not a slab cut at |z| <= h/2, is voxelized.
        self.assertTrue(voxels.mask[0, 2, :].all())
        self.assertTrue(voxels.mask[5, 3, :].all())
        self.assertFalse(voxels.mask[2:4, 2:4, :].any())

    def test_difference_translation_and_finite_height_match_problem_ir_fingerprint(self) -> None:
        base = fm.Box(size=(4.0, 4.0, 4.0), name="base")
        translated_cylinder = fm.Translate(
            fm.Cylinder(
                radius=1.0,
                height=2.0,
                axis=(0.0, 0.0, 1.0),
                name="tool_base",
            ),
            (1.0, 0.0, 0.0),
            name="tool",
        )
        translated_box = fm.Translate(
            fm.Box(size=(2.0, 2.0, 2.0), name="box_tool_base"),
            (1.0, 0.0, 0.0),
            name="box_tool",
        )

        cylinder_voxels = voxelize_geometry(
            fm.Difference(base=base, tool=translated_cylinder, name="difference"),
            (1.0, 1.0, 1.0),
        )
        box_voxels = voxelize_geometry(
            fm.Difference(base=base, tool=translated_box, name="box_difference"),
            (1.0, 1.0, 1.0),
        )
        expected_removed = [22, 23, 26, 27, 38, 39, 42, 43]
        authored_ir = fm.Difference(
            base=base, tool=translated_cylinder, name="difference"
        ).to_ir()
        self.assertEqual(authored_ir["kind"], "difference")
        self.assertEqual(authored_ir["tool"]["kind"], "translate")
        self.assertEqual(authored_ir["tool"]["by"], [1.0, 0.0, 0.0])
        self.assertEqual(cylinder_voxels.origin, (-2.0, -2.0, -2.0))
        self.assertEqual(cylinder_voxels.active_cell_count, 56)
        self.assertEqual(
            np.flatnonzero(~cylinder_voxels.mask).tolist(), expected_removed
        )
        self.assertEqual(
            np.flatnonzero(~box_voxels.mask).tolist(), expected_removed,
            "Python DSL and ProblemIR geometry fixtures must retain one 3D CSG fingerprint",
        )
        self.assertTrue(cylinder_voxels.mask[0, 1, 1])
        self.assertTrue(cylinder_voxels.mask[3, 1, 1])

    def test_voxel_mask_to_ir_uses_canonical_grid_order(self) -> None:
        voxels = voxelize_geometry(fm.Cylinder(radius=3.0, height=4.0), (1.0, 1.0, 1.0))

        ir = voxels.to_ir("pillar")

        self.assertEqual(ir["geometry_name"], "pillar")
        self.assertEqual(ir["cells"], [voxels.shape[2], voxels.shape[1], voxels.shape[0]])
        self.assertEqual(len(ir["active_mask"]), int(np.prod(voxels.shape)))

    def test_sin_waveguide_voxelization_uses_half_open_vertical_interval(self) -> None:
        geometry = fm.SinWaveguide(
            length=8.0,
            width=2.0,
            height=2.0,
            period=8.0,
            amplitude=1.0,
        )

        voxels = voxelize_geometry(geometry, (1.0, 1.0, 1.0))

        self.assertEqual(voxels.origin, (-4.0, -1.0, -2.0))
        self.assertEqual(voxels.shape, (4, 2, 8))
        self.assertTrue(bool(voxels.mask[2, 0, 3]))
        self.assertFalse(bool(voxels.mask[3, 0, 3]))

    def test_arch_waveguide_voxelization_tracks_arch_height_and_z0(self) -> None:
        geometry = fm.ArchWaveguide(
            length=8.0,
            width=2.0,
            height=2.0,
            arch_height=2.0,
            z0=1.0,
        )

        voxels = voxelize_geometry(geometry, (1.0, 1.0, 1.0))

        self.assertEqual(voxels.origin, (-4.0, -1.0, 0.0))
        self.assertEqual(voxels.shape, (4, 2, 8))
        self.assertTrue(bool(voxels.mask[2, 0, 1]))
        self.assertFalse(bool(voxels.mask[3, 0, 0]))

    def test_voxel_mask_load_transposes_xyz_assets_to_canonical_zyx(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "legacy_xyz_mask.npz"
            mask_xyz = np.zeros((2, 3, 4), dtype=np.bool_)
            mask_xyz[1, 2, 3] = True
            np.savez_compressed(
                path,
                mask=mask_xyz,
                cell_size=np.asarray((1.0, 1.0, 1.0), dtype=np.float64),
                origin=np.asarray((0.0, 0.0, 0.0), dtype=np.float64),
                mask_axis_order=np.asarray("xyz"),
            )

            voxels = VoxelMaskData.load(path)

        self.assertEqual(voxels.shape, (4, 3, 2))
        self.assertTrue(voxels.mask[3, 2, 1])
        self.assertEqual(voxels.to_ir("legacy")["cells"], [2, 3, 4])

    def test_imported_stl_export_passthrough(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            src = Path(tmp_dir) / "shape.stl"
            dst = Path(tmp_dir) / "copied.stl"
            src.write_text("solid shape\nendsolid shape\n", encoding="utf-8")

            exported = export_geometry_to_stl(fm.ImportedGeometry(source=str(src)), dst)

            self.assertEqual(exported, dst)
            self.assertEqual(dst.read_text(encoding="utf-8"), src.read_text(encoding="utf-8"))

    def test_anisotropic_stl_voxelization_produces_anisotropic_grid_and_validates_positive_cells(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "cube.stl"
            self._write_binary_cube_stl(path)
            geometry = fm.ImportedGeometry(source=str(path), name="cube")

            voxels = voxelize_geometry(geometry, (1.0, 0.5, 0.25))

            self.assertEqual(voxels.cell_size, (1.0, 0.5, 0.25))
            nz, ny, nx = voxels.shape
            self.assertGreater(nz, ny)
            self.assertGreater(ny, nx)
            self.assertGreater(voxels.active_cell_count, 0)

            with self.assertRaisesRegex(ValueError, "strictly positive"):
                voxelize_geometry(geometry, (1.0, 0.0, 1.0))

    def test_realize_fdm_grid_asset_uses_voxelization_contract(self) -> None:
        voxels = realize_fdm_grid_asset(
            fm.Cylinder(radius=3.0, height=4.0),
            fm.FDM(cell=(1.0, 1.0, 1.0)),
        )

        self.assertIsInstance(voxels, VoxelMaskData)
        self.assertGreater(voxels.active_cell_count, 0)

    def test_binary_stl_voxelization_falls_back_without_trimesh(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "cube.stl"
            self._write_binary_cube_stl(path)
            geometry = fm.ImportedGeometry(source=str(path), name="cube")

            with patch(
                "fullmag.meshing.voxelization._import_trimesh",
                side_effect=ImportError("missing trimesh"),
            ):
                voxels = voxelize_geometry(geometry, (1.0, 1.0, 1.0))

        self.assertEqual(voxels.shape, (2, 2, 2))
        self.assertEqual(voxels.active_cell_count, 8)
        self.assertAlmostEqual(voxels.origin[0], -1.0)
        self.assertAlmostEqual(voxels.origin[1], -1.0)
        self.assertAlmostEqual(voxels.origin[2], -1.0)

    def test_binary_stl_voxelization_falls_back_without_scipy(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "cube.stl"
            self._write_binary_cube_stl(path)
            geometry = fm.ImportedGeometry(source=str(path), name="cube")

            with patch(
                "fullmag.meshing.voxelization._import_trimesh_voxelization_stack",
                side_effect=ImportError("missing scipy"),
            ):
                voxels = voxelize_geometry(geometry, (1.0, 1.0, 1.0))

        self.assertEqual(voxels.shape, (2, 2, 2))
        self.assertEqual(voxels.active_cell_count, 8)
        self.assertAlmostEqual(voxels.origin[0], -1.0)
        self.assertAlmostEqual(voxels.origin[1], -1.0)
        self.assertAlmostEqual(voxels.origin[2], -1.0)

    def test_binary_stl_voxelization_respects_anisotropic_import_scale(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "cube.stl"
            self._write_binary_cube_stl(path)
            geometry = fm.ImportedGeometry(
                source=str(path),
                name="cube",
                scale=(2.0, 2.0, 0.5),
            )

            with patch(
                "fullmag.meshing.voxelization._import_trimesh",
                side_effect=ImportError("missing trimesh"),
            ):
                voxels = voxelize_geometry(geometry, (1.0, 1.0, 1.0))

        self.assertEqual(voxels.shape, (1, 4, 4))
        self.assertEqual(voxels.active_cell_count, 16)
        self.assertAlmostEqual(voxels.origin[0], -2.0)
        self.assertAlmostEqual(voxels.origin[1], -2.0)
        self.assertAlmostEqual(voxels.origin[2], -0.5)

    def test_binary_stl_voxelization_accepts_units_shortcut(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "cube.stl"
            self._write_binary_cube_stl(path)
            geometry_with_units = fm.ImportedGeometry(
                source=str(path),
                name="cube",
                units="nm",
            )
            geometry_with_scale = fm.ImportedGeometry(
                source=str(path),
                name="cube",
                scale=1e-9,
            )

            with patch(
                "fullmag.meshing.voxelization._import_trimesh",
                side_effect=ImportError("missing trimesh"),
            ), patch(
                "fullmag.meshing.gmsh_bridge.generate_mesh_from_file",
                side_effect=RuntimeError("force direct STL fallback"),
            ):
                voxels_with_units = voxelize_geometry(
                    geometry_with_units,
                    (1e-9, 1e-9, 1e-9),
                )
                voxels_with_scale = voxelize_geometry(
                    geometry_with_scale,
                    (1e-9, 1e-9, 1e-9),
                )

        self.assertEqual(voxels_with_units.shape, voxels_with_scale.shape)
        self.assertEqual(
            voxels_with_units.active_cell_count,
            voxels_with_scale.active_cell_count,
        )
        self.assertAlmostEqual(voxels_with_units.origin[0], voxels_with_scale.origin[0])
        self.assertAlmostEqual(voxels_with_units.origin[1], voxels_with_scale.origin[1])
        self.assertAlmostEqual(voxels_with_units.origin[2], voxels_with_scale.origin[2])

    def test_trimesh_voxelization_transposes_xyz_matrix_to_canonical_zyx(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "shape.stl"
            path.write_text("solid shape\nendsolid shape\n", encoding="utf-8")
            geometry = fm.ImportedGeometry(source=str(path), name="shape")

            class _FakeVoxelGrid:
                def __init__(self) -> None:
                    self.matrix = np.zeros((2, 3, 4), dtype=np.bool_)
                    self.matrix[1, 2, 3] = True
                    self.transform = np.asarray(
                        [
                            [1.0, 0.0, 0.0, -10.0],
                            [0.0, 1.0, 0.0, -20.0],
                            [0.0, 0.0, 1.0, -30.0],
                            [0.0, 0.0, 0.0, 1.0],
                        ],
                        dtype=np.float64,
                    )

                def fill(self) -> "_FakeVoxelGrid":
                    return self

            class _FakeMesh:
                def copy(self) -> "_FakeMesh":
                    return self

                def apply_transform(self, _transform: np.ndarray) -> None:
                    return None

                def voxelized(self, _pitch: float) -> _FakeVoxelGrid:
                    return _FakeVoxelGrid()

            class _FakeTrimesh:
                @staticmethod
                def load_mesh(_path: Path, force: str = "mesh") -> _FakeMesh:
                    self.assertEqual(force, "mesh")
                    return _FakeMesh()

            with patch(
                "fullmag.meshing.voxelization._import_trimesh_voxelization_stack",
                return_value=_FakeTrimesh,
            ):
                voxels = voxelize_geometry(geometry, (1.0, 1.0, 1.0))

        self.assertEqual(voxels.shape, (4, 3, 2))
        self.assertTrue(voxels.mask[3, 2, 1])
        self.assertEqual(voxels.to_ir("shape")["cells"], [2, 3, 4])
        self.assertAlmostEqual(voxels.origin[0], -10.0)
        self.assertAlmostEqual(voxels.origin[1], -20.0)
        self.assertAlmostEqual(voxels.origin[2], -30.0)

    def test_nanoflower_stl_fallback_keeps_nonempty_domain_at_nm_scale(self) -> None:
        nanoflower = Path(__file__).resolve().parents[3] / "examples" / "nanoflower.stl"
        geometry = fm.ImportedGeometry(
            source=str(nanoflower),
            name="nanoflower",
            units="nm",
        )

        with patch(
            "fullmag.meshing.voxelization._import_trimesh",
            side_effect=ImportError("missing trimesh"),
        ):
            voxels = voxelize_geometry(geometry, (5e-9, 5e-9, 5e-9))

        self.assertEqual(voxels.shape, (23, 66, 66))
        self.assertGreater(voxels.active_cell_count, 0)

    def test_stl_surface_meshing_retries_hxt_after_delaunay_plc_error(self) -> None:
        mesh = self._unit_tet_mesh()
        attempted: list[int] = []

        def _fake_stl_once(*_args: object, **kwargs: object) -> MeshData:
            options = kwargs.get("options")
            self.assertIsInstance(options, MeshOptions)
            attempted.append(int(options.algorithm_3d))
            if len(attempted) == 1:
                raise Exception("PLC Error:  A segment and a facet intersect at point")
            return mesh

        with patch(
            "fullmag.meshing._gmsh_generators._mesh_stl_surface_once",
            side_effect=_fake_stl_once,
        ):
            result = _mesh_stl_surface(
                Path("shape.stl"),
                hmax=100e-9,
                order=1,
                options=MeshOptions(algorithm_3d=ALGO_3D_DELAUNAY),
            )

        self.assertIs(result, mesh)
        self.assertEqual(attempted, [ALGO_3D_DELAUNAY, ALGO_3D_HXT])

    def test_stl_surface_meshing_retries_delaunay_after_hxt_failure(self) -> None:
        mesh = self._unit_tet_mesh()
        attempted: list[int] = []

        def _fake_stl_once(*_args: object, **kwargs: object) -> MeshData:
            options = kwargs.get("options")
            self.assertIsInstance(options, MeshOptions)
            attempted.append(int(options.algorithm_3d))
            if len(attempted) == 1:
                raise Exception("HXT 3D mesh failed")
            return mesh

        with patch(
            "fullmag.meshing._gmsh_generators._mesh_stl_surface_once",
            side_effect=_fake_stl_once,
        ):
            result = _mesh_stl_surface(
                Path("shape.stl"),
                hmax=100e-9,
                order=1,
                options=MeshOptions(algorithm_3d=ALGO_3D_HXT),
            )

        self.assertIs(result, mesh)
        self.assertEqual(attempted, [ALGO_3D_HXT, ALGO_3D_DELAUNAY])

    def test_stl_surface_meshing_retries_frontal_after_hxt_and_delaunay_boundary_failures(self) -> None:
        mesh = self._unit_tet_mesh()
        attempted: list[int] = []

        def _fake_stl_once(*_args: object, **kwargs: object) -> MeshData:
            options = kwargs.get("options")
            self.assertIsInstance(options, MeshOptions)
            attempted.append(int(options.algorithm_3d))
            if len(attempted) == 1:
                raise Exception("HXT 3D mesh failed")
            if len(attempted) == 2:
                raise Exception("Invalid boundary mesh (overlapping facets) on surface 2 surface 120")
            return mesh

        with patch(
            "fullmag.meshing._gmsh_generators._mesh_stl_surface_once",
            side_effect=_fake_stl_once,
        ):
            result = _mesh_stl_surface(
                Path("shape.stl"),
                hmax=100e-9,
                order=1,
                options=MeshOptions(algorithm_3d=ALGO_3D_HXT),
            )

        self.assertIs(result, mesh)
        self.assertEqual(
            attempted,
            [ALGO_3D_HXT, ALGO_3D_DELAUNAY, ALGO_3D_FRONTAL],
        )

    def test_stl_surface_meshing_reparametrizes_after_overlapping_ordinary_patches(self) -> None:
        mesh = self._unit_tet_mesh()
        attempts: list[tuple[int, bool]] = []

        def _fake_stl_once(*_args: object, **kwargs: object) -> MeshData:
            options = kwargs.get("options")
            force = bool(kwargs.get("force_reparametrize"))
            attempts.append((int(options.algorithm_3d), force))
            kwargs["reparametrize_log"].append(force)
            if not force:
                raise Exception("Invalid boundary mesh (overlapping facets) on surface 2 surface 3")
            return mesh

        with patch(
            "fullmag.meshing._gmsh_generators._mesh_stl_surface_once",
            side_effect=_fake_stl_once,
        ):
            result = _mesh_stl_surface(
                Path("shape.stl"),
                hmax=100e-9,
                order=1,
                options=MeshOptions(algorithm_3d=ALGO_3D_DELAUNAY),
            )

        self.assertIs(result, mesh)
        self.assertEqual(attempts, [(ALGO_3D_DELAUNAY, False), (ALGO_3D_DELAUNAY, True)])

    def test_stl_surface_meshing_switches_algorithm_after_reparametrized_failure(self) -> None:
        mesh = self._unit_tet_mesh()
        attempts: list[tuple[int, bool]] = []

        def _fake_stl_once(*_args: object, **kwargs: object) -> MeshData:
            options = kwargs.get("options")
            force = bool(kwargs.get("force_reparametrize"))
            attempts.append((int(options.algorithm_3d), force))
            kwargs["reparametrize_log"].append(force)
            if len(attempts) < 3:
                raise Exception("Invalid boundary mesh (overlapping facets) on surface 2 surface 3")
            return mesh

        with patch(
            "fullmag.meshing._gmsh_generators._mesh_stl_surface_once",
            side_effect=_fake_stl_once,
        ):
            result = _mesh_stl_surface(
                Path("shape.stl"),
                hmax=100e-9,
                order=1,
                options=MeshOptions(algorithm_3d=ALGO_3D_DELAUNAY),
            )

        self.assertIs(result, mesh)
        self.assertEqual(
            attempts,
            [(ALGO_3D_DELAUNAY, False), (ALGO_3D_DELAUNAY, True), (ALGO_3D_HXT, True)],
        )

    def test_component_mesh_reparametrizes_after_overlapping_ordinary_patches(self) -> None:
        from fullmag.meshing import _gmsh_generators as generators

        sentinel = object()
        forces: list[bool] = []

        def _fake_once(*_args: object, **kwargs: object) -> object:
            force = bool(kwargs["force_reparametrize"])
            forces.append(force)
            if kwargs["reparametrize_log"] is not None:
                kwargs["reparametrize_log"].append(force)
            if not force:
                raise Exception("Invalid boundary mesh (overlapping facets) on surface 2 surface 3")
            return sentinel

        with patch.object(
            generators,
            "_generate_shared_domain_mesh_from_components_once",
            side_effect=_fake_once,
        ):
            result = generators.generate_shared_domain_mesh_from_components(
                [object()], hmax=1e-7,
            )

        self.assertIs(result, sentinel)
        self.assertEqual(forces, [False, True])

    def test_component_mesh_does_not_repeat_an_already_reparametrized_failure(self) -> None:
        from fullmag.meshing import _gmsh_generators as generators

        forces: list[bool] = []

        def _fake_once(*_args: object, **kwargs: object) -> object:
            forces.append(bool(kwargs["force_reparametrize"]))
            kwargs["reparametrize_log"].append(True)
            raise Exception("Invalid boundary mesh (overlapping facets) on surface 2 surface 3")

        with patch.object(
            generators,
            "_generate_shared_domain_mesh_from_components_once",
            side_effect=_fake_once,
        ):
            with self.assertRaisesRegex(Exception, "overlapping facets"):
                generators.generate_shared_domain_mesh_from_components(
                    [object()], hmax=1e-7,
                )

        self.assertEqual(forces, [False])

    def test_stl_volume_model_retries_geometry_recovery_with_reparametrization(self) -> None:
        test_case = self

        class _FakeMesh:
            def __init__(self) -> None:
                self.classify_reparametrize: list[bool] = []
                self.create_calls = 0
                self.merged = False

            def getElements(self, dim: int, tag: int = -1):
                test_case.assertEqual(dim, 2)
                if not self.merged:
                    return [], [], []
                faces = np.array([[1,3,2],[1,2,4],[2,3,4],[3,1,4]])
                return [2], [np.arange(1,5)], [faces.reshape(-1)]

            def getNodes(self):
                return np.arange(1,5), np.array([[0.,0.,0.],[1.,0.,0.],[0.,1.,0.],[0.,0.,1.]]).reshape(-1), []

            def classifySurfaces(
                self,
                _angle: float,
                *,
                boundary: bool,
                forReparametrization: bool,
                curveAngle: float,
            ) -> None:
                test_case.assertTrue(boundary)
                test_case.assertGreater(curveAngle, 0.0)
                self.classify_reparametrize.append(forReparametrization)

            def createGeometry(self) -> None:
                self.create_calls += 1
                if self.create_calls == 1:
                    raise Exception("Wrong topology of boundary mesh for parametrization")

        class _FakeGeo:
            def __init__(self) -> None:
                self.synchronized = False

            def addSurfaceLoop(self, tags: list[int]) -> int:
                test_case.assertEqual(tags, [5])
                return 6

            def addVolume(self, loops: list[int]) -> int:
                test_case.assertEqual(loops, [6])
                return 7

            def synchronize(self) -> None:
                self.synchronized = True

        class _FakeModel:
            def __init__(self) -> None:
                self.mesh = _FakeMesh()
                self.geo = _FakeGeo()
                self.added: list[str] = []

            def add(self, name: str) -> None:
                self.added.append(name)

            def getEntities(self, dim: int) -> list[tuple[int, int]]:
                return [(2, 5)] if dim == 2 else []

            def getBoundary(
                self,
                _entities: list[tuple[int, int]],
                *,
                oriented: bool,
            ) -> list[tuple[int, int]]:
                test_case.assertFalse(oriented)
                return []

        class _FakeGmsh:
            def __init__(self) -> None:
                self.model = _FakeModel()
                self.clear_calls = 0
                self.merged: list[str] = []

            def merge(self, path: str) -> None:
                self.merged.append(path)
                self.model.mesh.merged = True

            def clear(self) -> None:
                self.clear_calls += 1
                self.model.mesh.merged = False

        fake_gmsh = _FakeGmsh()

        volumes, surfaces = _build_stl_volume_model(fake_gmsh, Path("shape.stl"))

        self.assertEqual(volumes, [7])
        self.assertEqual(surfaces, [5])
        self.assertEqual(fake_gmsh.clear_calls, 1)
        self.assertEqual(fake_gmsh.merged, ["shape.stl", "shape.stl"])
        self.assertEqual(fake_gmsh.model.added, ["shape"])
        self.assertEqual(
            fake_gmsh.model.mesh.classify_reparametrize,
            [False, True],
        )
        self.assertTrue(fake_gmsh.model.geo.synchronized)

    @unittest.skip("Skipped due to known Gmsh C++ Delaunay intersections on complex nanoflower STL boundaries")
    def test_two_nanoflower_shared_domain_hmax_changes_total_tetra_count(self) -> None:
        coarse_mesh, coarse_markers = self._realize_two_nanoflower_shared_domain(
            airbox_hmax=120e-9,
            default_hmax=120e-9,
        )
        fine_object_mesh, fine_object_markers = self._realize_two_nanoflower_shared_domain(
            airbox_hmax=120e-9,
            default_hmax=120e-9,
            left_hmax=12e-9,
        )
        very_fine_object_mesh, very_fine_object_markers = self._realize_two_nanoflower_shared_domain(
            airbox_hmax=120e-9,
            default_hmax=120e-9,
            left_hmax=6e-9,
        )
        fine_airbox_mesh, fine_airbox_markers = self._realize_two_nanoflower_shared_domain(
            airbox_hmax=35e-9,
            default_hmax=120e-9,
        )

        coarse_counts = self._partition_tetra_counts(coarse_mesh, coarse_markers)
        fine_object_counts = self._partition_tetra_counts(fine_object_mesh, fine_object_markers)
        very_fine_object_counts = self._partition_tetra_counts(
            very_fine_object_mesh,
            very_fine_object_markers,
        )
        fine_airbox_counts = self._partition_tetra_counts(fine_airbox_mesh, fine_airbox_markers)

        self.assertEqual(len(coarse_markers), 2)
        self.assertEqual(len(fine_object_markers), 2)
        self.assertEqual(len(very_fine_object_markers), 2)
        self.assertEqual(len(fine_airbox_markers), 2)
        self.assertGreater(fine_object_mesh.n_elements, coarse_mesh.n_elements)
        self.assertGreater(very_fine_object_mesh.n_elements, fine_object_mesh.n_elements)
        self.assertGreater(fine_airbox_mesh.n_elements, coarse_mesh.n_elements)
        self.assertGreater(
            fine_object_counts["nanoflower_left_geom"],
            coarse_counts["nanoflower_left_geom"],
        )
        self.assertGreater(
            very_fine_object_counts["nanoflower_left_geom"],
            fine_object_counts["nanoflower_left_geom"],
        )
        self.assertLess(fine_object_counts["airbox"], fine_airbox_counts["airbox"])
        # With a conforming shared-domain mesh, an extremely fine object
        # surface can legitimately create many interface-adjacent air tetrahedra.
        # The airbox-specific regression is covered by the moderate object
        # refinement case above; the very-fine case is validated by the body
        # partition growth assertions.
        right_key = next(
            (key for key in fine_object_counts if key != "airbox" and "right" in key),
            None,
        )
        if right_key is not None and right_key in fine_airbox_counts:
            self.assertLess(
                fine_object_counts[right_key],
                fine_airbox_counts[right_key],
            )
            self.assertLess(
                very_fine_object_counts[right_key],
                fine_airbox_counts[right_key],
            )

    def test_realize_fem_mesh_asset_prefers_prebuilt_mesh_when_given(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "mesh.vtk"
            path.write_text("# vtk DataFile Version 2.0\nplaceholder\n", encoding="utf-8")

            with patch(
                "fullmag.meshing.asset_pipeline.generate_mesh_from_file",
                return_value=MeshData.from_legacy_tet4(
                    nodes=np.asarray(
                        [
                            [0.0, 0.0, 0.0],
                            [1.0, 0.0, 0.0],
                            [0.0, 1.0, 0.0],
                            [0.0, 0.0, 1.0],
                        ]
                    ),
                    elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
                    element_markers=np.asarray([1], dtype=np.int32),
                    boundary_faces=np.asarray([[0, 1, 2]], dtype=np.int32),
                    boundary_markers=np.asarray([1], dtype=np.int32),
                ),
            ) as mocked:
                mesh = realize_fem_mesh_asset(
                    fm.Box(size=(1.0, 1.0, 1.0)),
                    fm.FEM(order=1, hmax=0.1, mesh=str(path)),
                )

            mocked.assert_called_once()
            self.assertIsInstance(mesh, MeshData)

    def test_realize_fem_mesh_asset_rejects_surface_only_imported_geometry(self) -> None:
        preview = {
            "nodes": [
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
            ],
            "cell_types": [],
            "cell_offsets": [0],
            "cell_nodes": [],
            "facet_types": ["tri3"],
            "facet_roles": ["exterior"],
            "facet_offsets": [0, 3],
            "facet_nodes": [0, 1, 2],
        }

        with patch(
            "fullmag.meshing.asset_pipeline.build_surface_preview_payload",
            return_value=preview,
        ):
            with self.assertRaisesRegex(ValueError, "surface_preview_mesh"):
                realize_fem_mesh_asset(
                    fm.ImportedGeometry(
                        source="shape.stl",
                        name="shape",
                        volume="surface",
                    ),
                    fm.FEM(order=1, hmax=0.1),
                )

    def test_realize_fem_mesh_asset_rejects_study_universe_on_preview_route(self) -> None:
        with patch("fullmag.meshing.asset_pipeline.generate_mesh") as generator:
            with self.assertRaisesRegex(ValueError, "fem_mesh_preview_ignores_study_universe"):
                realize_fem_mesh_asset(
                    fm.Box(size=(1.0, 1.0, 1.0)),
                    fm.FEM(order=1, hmax=0.1),
                    study_universe={"mode": "auto", "padding": [1.0, 1.0, 1.0]},
                )
        generator.assert_not_called()

    def test_generate_mesh_from_json_works_without_optional_meshing_stack(self) -> None:
        mesh = self._unit_tet_mesh()

        with tempfile.TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "mesh.json"
            mesh.save(path)
            loaded = realize_fem_mesh_asset(
                fm.Box(size=(1.0, 1.0, 1.0)),
                fm.FEM(order=1, hmax=0.1, mesh=str(path)),
            )

        self.assertIsInstance(loaded, MeshData)
        np.testing.assert_allclose(mesh.nodes, loaded.nodes)
        np.testing.assert_array_equal(mesh.elements, loaded.elements)

    def test_realize_fem_domain_mesh_asset_prefers_source_markers_over_point_containment(self) -> None:
        left = fm.Box(size=(1.0, 1.0, 1.0), name="left")
        right = fm.Box(size=(1.0, 1.0, 1.0), name="right").translate((2.0, 0.0, 0.0))

        shared_domain_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [-0.5, -0.5, -0.5],
                    [0.5, -0.5, -0.5],
                    [-0.5, 0.5, -0.5],
                    [-0.5, -0.5, 0.5],
                    [1.5, -0.5, -0.5],
                    [2.5, -0.5, -0.5],
                    [1.5, 0.5, -0.5],
                    [1.5, -0.5, 0.5],
                    [-2.0, -2.0, -2.0],
                    [4.0, -2.0, -2.0],
                    [-2.0, 2.0, -2.0],
                    [-2.0, -2.0, 2.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 3],
                    [4, 5, 6, 7],
                    [8, 9, 10, 11],
                ],
                dtype=np.int32,
            ),
            element_markers=np.asarray([1, 2, 3], dtype=np.int32),
            boundary_faces=np.asarray([[0, 1, 2], [4, 5, 6], [8, 9, 10]], dtype=np.int32),
            boundary_markers=np.asarray([10, 10, 99], dtype=np.int32),
        )

        class _FakeSurface:
            vertices = np.asarray(
                [
                    [-0.5, -0.5, -0.5],
                    [0.5, -0.5, -0.5],
                    [-0.5, 0.5, -0.5],
                    [-0.5, -0.5, 0.5],
                ],
                dtype=np.float64,
            )

            def copy(self) -> "_FakeSurface":
                return self

            def export(self, path: Path, *, file_type: str) -> None:
                assert file_type == "stl_ascii"
                path.write_text("solid fake\nendsolid fake\n", encoding="utf-8")

        fake_trimesh = type(
            "FakeTrimesh",
            (),
            {
                "util": type(
                    "Util",
                    (),
                    {"concatenate": staticmethod(lambda meshes: _FakeSurface())},
                )
            },
        )

        with patch(
            "fullmag.meshing._gmsh_occ.is_occ_compatible",
            return_value=False,
        ), patch(
            "fullmag.meshing.asset_pipeline._import_trimesh",
            return_value=fake_trimesh,
        ), patch(
            "fullmag.meshing.asset_pipeline._geometry_to_trimesh",
            return_value=_FakeSurface(),
        ), patch(
            "fullmag.meshing.asset_pipeline.generate_shared_domain_mesh_from_components",
            side_effect=RuntimeError("fixture exercises the legacy mesh fake"),
        ) as generate_component_mesh, patch(
            "fullmag.meshing.gmsh_bridge.generate_mesh_from_file",
            return_value=shared_domain_mesh,
        ), patch(
            "fullmag.meshing.asset_pipeline._contains_points_in_geometry",
            side_effect=AssertionError("point containment fallback should not run"),
        ):
            mesh, region_markers = realize_fem_domain_mesh_asset(
                [left, right],
                fm.FEM(order=1, hmax=0.1),
                study_universe={"mode": "manual", "size": [8.0, 8.0, 8.0], "center": [0.0, 0.0, 0.0]},
            )

        generate_component_mesh.assert_called_once()
        np.testing.assert_array_equal(mesh.element_markers, np.asarray([1, 2, 0], dtype=np.int32))
        self.assertEqual(region_markers[0], {"geometry_name": "left", "marker": 1})
        self.assertEqual(region_markers[1]["marker"], 2)
        self.assertIn("right", region_markers[1]["geometry_name"])

    def test_realize_fem_domain_mesh_asset_from_components_uses_component_markers(self) -> None:
        left = fm.Box(size=(1.0, 1.0, 1.0), name="left")
        right = fm.Box(size=(1.0, 1.0, 1.0), name="right").translate((2.0, 0.0, 0.0))

        shared_domain_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [-0.5, -0.5, -0.5],
                    [0.5, -0.5, -0.5],
                    [-0.5, 0.5, -0.5],
                    [-0.5, -0.5, 0.5],
                    [1.5, -0.5, -0.5],
                    [2.5, -0.5, -0.5],
                    [1.5, 0.5, -0.5],
                    [1.5, -0.5, 0.5],
                    [-2.0, -2.0, -2.0],
                    [4.0, -2.0, -2.0],
                    [-2.0, 2.0, -2.0],
                    [-2.0, -2.0, 2.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 3],
                    [4, 5, 6, 7],
                    [8, 9, 10, 11],
                ],
                dtype=np.int32,
            ),
            element_markers=np.asarray([1, 2, 3], dtype=np.int32),
            boundary_faces=np.asarray([[0, 1, 2], [4, 5, 6], [8, 9, 10]], dtype=np.int32),
            boundary_markers=np.asarray([10, 10, 99], dtype=np.int32),
        )

        class _FakeSurface:
            vertices = np.asarray(
                [
                    [-0.5, -0.5, -0.5],
                    [0.5, -0.5, -0.5],
                    [-0.5, 0.5, -0.5],
                    [-0.5, -0.5, 0.5],
                ],
                dtype=np.float64,
            )

            def copy(self) -> "_FakeSurface":
                return self

            def export(self, path: Path, *, file_type: str) -> None:
                assert file_type == "stl_ascii"
                path.write_text("solid fake\nendsolid fake\n", encoding="utf-8")

        fake_result = SharedDomainMeshResult(
            mesh=shared_domain_mesh,
            component_marker_tags={left.geometry_name: 1, right.geometry_name: 2},
            component_volume_tags={left.geometry_name: [11], right.geometry_name: [12]},
            component_surface_tags={left.geometry_name: [21], right.geometry_name: [22]},
            interface_surface_tags=[21, 22],
            outer_boundary_surface_tags=[31, 32, 33, 34, 35, 36],
        )

        with patch(
            "fullmag.meshing._gmsh_occ.is_occ_compatible",
            return_value=False,
        ), patch(
            "fullmag.meshing.asset_pipeline._import_trimesh",
            return_value=object(),
        ), patch(
            "fullmag.meshing.asset_pipeline._geometry_to_trimesh",
            return_value=_FakeSurface(),
        ), patch(
            "fullmag.meshing.asset_pipeline.generate_shared_domain_mesh_from_components",
            return_value=fake_result,
        ), patch(
            "fullmag.meshing.asset_pipeline._match_geometry_bounds_to_source_markers",
            side_effect=AssertionError("bbox mapping should not run for component-aware path"),
        ), patch(
            "fullmag.meshing.asset_pipeline._contains_points_in_geometry",
            side_effect=AssertionError("point containment fallback should not run"),
        ):
            mesh, region_markers = realize_fem_domain_mesh_asset_from_components(
                [left, right],
                fm.FEM(order=1, hmax=0.1),
                study_universe={"mode": "manual", "size": [8.0, 8.0, 8.0], "center": [0.0, 0.0, 0.0]},
            )

        np.testing.assert_array_equal(mesh.element_markers, np.asarray([1, 2, 0], dtype=np.int32))
        self.assertEqual(region_markers[0], {"geometry_name": left.geometry_name, "marker": 1})
        self.assertEqual(region_markers[1], {"geometry_name": right.geometry_name, "marker": 2})

    def test_generated_frozen_magnetic_submesh_mode_requires_explicit_source(self) -> None:
        film = fm.Box(size=(200e-9, 200e-9, 10e-9), name="film")
        shared_domain_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [-100e-9, -100e-9, -5e-9],
                    [100e-9, -100e-9, -5e-9],
                    [-100e-9, 100e-9, -5e-9],
                    [-100e-9, -100e-9, 5e-9],
                    [-200e-9, -200e-9, -90e-9],
                    [200e-9, -200e-9, -90e-9],
                    [-200e-9, 200e-9, -90e-9],
                    [-200e-9, -200e-9, 90e-9],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 3],
                    [4, 5, 6, 7],
                ],
                dtype=np.int32,
            ),
            element_markers=np.asarray([1, 2], dtype=np.int32),
            boundary_faces=np.asarray([[0, 1, 2], [4, 5, 6]], dtype=np.int32),
            boundary_markers=np.asarray([10, 99], dtype=np.int32),
        )

        class _FakeSurface:
            vertices = np.asarray(
                [
                    [-100e-9, -100e-9, -5e-9],
                    [100e-9, -100e-9, -5e-9],
                    [-100e-9, 100e-9, -5e-9],
                    [-100e-9, -100e-9, 5e-9],
                ],
                dtype=np.float64,
            )

            def copy(self) -> "_FakeSurface":
                return self

            def export(self, path: Path, *, file_type: str) -> None:
                assert file_type == "stl_ascii"
                path.write_text("solid fake\nendsolid fake\n", encoding="utf-8")

        fake_result = SharedDomainMeshResult(
            mesh=shared_domain_mesh,
            component_marker_tags={film.geometry_name: 1},
            component_volume_tags={film.geometry_name: [11]},
            component_surface_tags={film.geometry_name: [21]},
            interface_surface_tags=[21],
            outer_boundary_surface_tags=[31, 32, 33, 34, 35, 36],
        )

        with patch(
            "fullmag.meshing._gmsh_occ.is_occ_compatible",
            return_value=False,
        ), patch(
            "fullmag.meshing.asset_pipeline._import_trimesh",
            return_value=object(),
        ), patch(
            "fullmag.meshing.asset_pipeline._geometry_to_trimesh",
            return_value=_FakeSurface(),
        ), patch(
            "fullmag.meshing.asset_pipeline.generate_shared_domain_mesh_from_components",
            return_value=fake_result,
        ):
            with self.assertRaisesRegex(
                ValueError,
                "generated_frozen_magnetic_submesh.*frozen_magnetic_submesh_source",
            ):
                realize_fem_domain_mesh_asset_from_components_with_report(
                    [film],
                    fm.FEM(order=1, hmax=20e-9),
                    study_universe={
                        "mode": "manual",
                        "size": [400e-9, 400e-9, 180e-9],
                        "center": [0.0, 0.0, 0.0],
                    },
                    mesh_workflow={
                        "domain_mesh_mode": "generated_frozen_magnetic_submesh",
                    },
                )

    def test_unknown_domain_mesh_mode_is_rejected(self) -> None:
        film = fm.Box(size=(200e-9, 200e-9, 10e-9), name="film")

        with self.assertRaisesRegex(
            ValueError,
            "unknown domain_mesh_mode.*explicit_shared_domain_mesh.*generated_frozen_magnetic_submesh.*generated_shared_domain_mesh",
        ):
            realize_fem_domain_mesh_asset_from_components_with_report(
                [film],
                fm.FEM(order=1, hmax=20e-9),
                mesh_workflow={
                    "domain_mesh_mode": "generated_frozn_magnetic_submesh",
                },
            )

    def test_authored_mesh_operation_without_executor_fails_closed(self) -> None:
        film = fm.Box(size=(200e-9, 200e-9, 10e-9), name="film")

        with self.assertRaisesRegex(
            ValueError,
            "mesh operation executor unavailable: kind='refine' scope='film'",
        ):
            realize_fem_domain_mesh_asset_from_components_with_report(
                [film],
                fm.FEM(order=1, hmax=20e-9),
                mesh_workflow={
                    "operations": [
                        {"geometry": "film", "kind": "refine", "params": {"steps": 1}}
                    ],
                },
            )

    def test_direct_per_object_mesh_operation_without_executor_fails_closed(self) -> None:
        film = fm.Box(size=(200e-9, 200e-9, 10e-9), name="film")

        with self.assertRaisesRegex(
            ValueError,
            "mesh operation executor unavailable: kind='refine' scope='film'",
        ):
            realize_fem_domain_mesh_asset_from_components_with_report(
                [film],
                fm.FEM(order=1, hmax=20e-9),
                per_object_recipes={
                    "film": PerObjectMeshRecipe(
                        operations=[MeshOperation(kind="refine")]
                    )
                },
            )

    def test_frozen_magnetic_submesh_source_loads_mesh_markers_and_interface_faces(self) -> None:
        frozen_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 10], dtype=np.int32),
        )

        with tempfile.TemporaryDirectory() as tmp_dir:
            mesh_path = Path(tmp_dir) / "frozen_film.npz"
            frozen_mesh.save(mesh_path)
            payload = mesh_asset_pipeline._load_frozen_magnetic_submesh_source(
                {
                    "mesh_source": str(mesh_path),
                    "region_markers": [
                        {"geometry_name": "film", "marker": 1},
                    ],
                }
            )

        self.assertEqual(payload.mesh.n_nodes, 4)
        self.assertEqual(payload.region_markers, [{"geometry_name": "film", "marker": 1}])
        np.testing.assert_array_equal(
            payload.interface_facet_ordinals,
            np.arange(frozen_mesh.n_boundary_faces, dtype=np.int64),
        )
        self.assertEqual(len(payload.magnetic_submesh_signatures), 1)
        self.assertEqual(payload.magnetic_submesh_signatures[0]["geometry_name"], "film")
        self.assertEqual(payload.magnetic_submesh_signatures[0]["tetra_count"], 1)
        self.assertIsInstance(payload.magnetic_submesh_signatures[0]["digest"], str)

    def test_frozen_magnetic_submesh_source_rejects_sidecar_node_count_drift(self) -> None:
        frozen_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 10], dtype=np.int32),
        )

        with tempfile.TemporaryDirectory() as tmp_dir:
            mesh_path = Path(tmp_dir) / "frozen_film.npz"
            frozen_mesh.save(mesh_path)
            report_path = Path(f"{mesh_path}.report.json")
            report_path.write_text(
                json.dumps(
                    {
                        "frozen_magnetic_submesh_invariants": {
                            "node_count": 5,
                            "element_count": 1,
                            "interface_boundary_face_count": 4,
                            "periodic_boundary_pair_count": 0,
                            "periodic_node_pair_count": 0,
                            "periodic_boundary_pair_counts_by_id": {},
                            "periodic_node_pair_counts_by_id": {},
                            "magnetic_submesh_signatures": [
                                {
                                    "geometry_name": "film",
                                    "marker": 1,
                                    "node_count": 4,
                                    "tetra_count": 1,
                                    "edge_count": 6,
                                    "coordinate_quantization_m": 1.0e-12,
                                    "digest": "placeholder",
                                }
                            ],
                        }
                    }
                ),
                encoding="utf-8",
            )

            with self.assertRaisesRegex(
                ValueError,
                "inconsistent frozen magnetic submesh.*node_count expected 5, got 4",
            ):
                mesh_asset_pipeline._load_frozen_magnetic_submesh_source(
                    {
                        "mesh_source": str(mesh_path),
                        "region_markers": [
                            {"geometry_name": "film", "marker": 1},
                        ],
                    }
                )

    def test_frozen_magnetic_submesh_source_rejects_sidecar_periodic_pair_drift(self) -> None:
        frozen_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 10], dtype=np.int32),
            periodic_boundary_pairs=[
                {"pair_id": "x_faces", "marker_a": 21, "marker_b": 22},
            ],
            periodic_node_pairs=[
                {"pair_id": "x_faces", "node_a": 0, "node_b": 1},
            ],
        )

        with tempfile.TemporaryDirectory() as tmp_dir:
            mesh_path = Path(tmp_dir) / "frozen_film.npz"
            frozen_mesh.save(mesh_path)
            report_path = Path(f"{mesh_path}.report.json")
            report_path.write_text(
                json.dumps(
                    {
                        "frozen_magnetic_submesh_invariants": {
                            "node_count": 4,
                            "element_count": 1,
                            "interface_boundary_face_count": 4,
                            "periodic_boundary_pair_count": 1,
                            "periodic_node_pair_count": 2,
                            "periodic_boundary_pair_counts_by_id": {"x_faces": 1},
                            "periodic_node_pair_counts_by_id": {"x_faces": 2},
                            "magnetic_submesh_signatures": [
                                {
                                    "geometry_name": "film",
                                    "marker": 1,
                                    "node_count": 4,
                                    "tetra_count": 1,
                                    "edge_count": 6,
                                    "coordinate_quantization_m": 1.0e-12,
                                    "digest": "placeholder",
                                }
                            ],
                        }
                    }
                ),
                encoding="utf-8",
            )

            with self.assertRaisesRegex(
                ValueError,
                "inconsistent frozen magnetic submesh.*periodic_node_pair_counts_by_id\\['x_faces'\\] expected 2, got 1",
            ):
                mesh_asset_pipeline._load_frozen_magnetic_submesh_source(
                    {
                        "mesh_source": str(mesh_path),
                        "region_markers": [
                            {"geometry_name": "film", "marker": 1},
                        ],
                    }
                )

    def test_extract_frozen_magnetic_submesh_from_shared_domain_preserves_interface_faces(self) -> None:
        shared_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [0.0, 0.0, -1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 3],
                    [0, 1, 2, 4],
                ],
                dtype=np.int32,
            ),
            element_markers=np.asarray([1, 0], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [0, 1, 4],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 99], dtype=np.int32),
        )

        payload = mesh_asset_pipeline._extract_frozen_magnetic_submesh(
            shared_mesh,
            [{"geometry_name": "film", "marker": 1}],
            geometry_name="film",
        )

        self.assertEqual(payload.region_markers, [{"geometry_name": "film", "marker": 1}])
        np.testing.assert_array_equal(payload.mesh.nodes, shared_mesh.nodes[:4])
        np.testing.assert_array_equal(payload.mesh.elements, np.asarray([[0, 1, 2, 3]], dtype=np.int32))
        np.testing.assert_array_equal(payload.mesh.element_markers, np.asarray([1], dtype=np.int32))
        np.testing.assert_array_equal(payload.interface_facet_ordinals, [0, 1, 2])
        np.testing.assert_array_equal(payload.mesh.boundary_faces, [[0, 1, 2], [0, 1, 3], [0, 2, 3]])
        self.assertEqual(payload.magnetic_submesh_signatures[0]["geometry_name"], "film")
        self.assertEqual(payload.magnetic_submesh_signatures[0]["tetra_count"], 1)

    def test_extract_frozen_magnetic_submesh_excludes_periodic_boundary_faces(self) -> None:
        shared_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 1.0, 0.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 3],
                    [1, 2, 3, 4],
                ],
                dtype=np.int32,
            ),
            element_markers=np.asarray([1, 1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [1, 2, 4],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 102, 99], dtype=np.int32),
        )

        payload = mesh_asset_pipeline._extract_frozen_magnetic_submesh(
            shared_mesh,
            [{"geometry_name": "film", "marker": 1}],
            geometry_name="film",
        )

        np.testing.assert_array_equal(payload.interface_facet_ordinals, [0])
        np.testing.assert_array_equal(payload.mesh.boundary_faces, [[0, 1, 2]])
        np.testing.assert_array_equal(payload.mesh.boundary_markers, np.asarray([10], dtype=np.int32))

    def test_generated_frozen_magnetic_submesh_mode_validates_source_before_generator_gap(self) -> None:
        film = fm.Box(size=(200e-9, 200e-9, 10e-9), name="film")
        frozen_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 10], dtype=np.int32),
        )

        with tempfile.TemporaryDirectory() as tmp_dir:
            mesh_path = Path(tmp_dir) / "frozen_film.npz"
            frozen_mesh.save(mesh_path)
            with self.assertRaisesRegex(
                ValueError,
                "references marker 2.*element_markers.*\\[1\\]",
            ):
                realize_fem_domain_mesh_asset_from_components_with_report(
                    [film],
                    fm.FEM(order=1, hmax=20e-9),
                    study_universe={
                        "mode": "manual",
                        "size": [400e-9, 400e-9, 180e-9],
                        "center": [0.0, 0.0, 0.0],
                    },
                    mesh_workflow={
                        "domain_mesh_mode": "generated_frozen_magnetic_submesh",
                        "frozen_magnetic_submesh_source": {
                            "mesh_source": str(mesh_path),
                            "region_markers": [
                                {"geometry_name": "film", "marker": 2},
                            ],
                        },
                    },
                )

    def test_frozen_air_filter_rejects_tet_with_vertex_inside_magnetic_submesh(self) -> None:
        frozen_payload = mesh_asset_pipeline.FrozenMagneticSubmeshPayload(
            mesh=MeshData.from_legacy_tet4(
                nodes=np.asarray(
                    [
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0],
                        [0.0, 0.0, 1.0],
                    ],
                    dtype=np.float64,
                ),
                elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
                element_markers=np.asarray([1], dtype=np.int32),
                boundary_faces=np.asarray([[0, 1, 2]], dtype=np.int32),
                boundary_markers=np.asarray([10], dtype=np.int32),
            ),
            region_markers=[{"geometry_name": "film", "marker": 1}],
            interface_facet_ordinals=np.asarray([0], dtype=np.int64),
            magnetic_submesh_signatures=[],
        )
        generated_air = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.1, 0.1, 0.1],
                    [2.0, 0.0, 0.0],
                    [0.0, 2.0, 0.0],
                    [0.0, 0.0, 2.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([0], dtype=np.int32),
            boundary_faces=np.asarray([[1, 2, 3]], dtype=np.int32),
            boundary_markers=np.asarray([99], dtype=np.int32),
        )

        keep = mesh_asset_pipeline._air_element_mask_outside_frozen_magnetic_submesh(
            generated_air,
            frozen_payload,
        )

        np.testing.assert_array_equal(keep, np.asarray([False], dtype=bool))

    def test_filter_boundary_faces_drops_faces_without_kept_air_tet(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [2.0, 0.0, 0.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 3],
                    [1, 2, 3, 4],
                ],
                dtype=np.int32,
            ),
            element_markers=np.asarray([0, 0], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [1, 2, 4],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([99, 99], dtype=np.int32),
        )

        boundary_faces, boundary_markers = mesh_asset_pipeline._boundary_faces_for_kept_elements(
            mesh,
            np.asarray([False, True], dtype=bool),
        )

        np.testing.assert_array_equal(boundary_faces, np.asarray([[1, 2, 4]], dtype=np.int32))
        np.testing.assert_array_equal(boundary_markers, np.asarray([99], dtype=np.int32))

    def test_merge_frozen_magnetic_submesh_with_air_mesh_preserves_magnetic_indices(self) -> None:
        frozen_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 10], dtype=np.int32),
        )
        payload = mesh_asset_pipeline.FrozenMagneticSubmeshPayload(
            mesh=frozen_mesh,
            region_markers=[{"geometry_name": "film", "marker": 1}],
            interface_facet_ordinals=np.arange(
                frozen_mesh.n_boundary_faces,
                dtype=np.int64,
            ),
            magnetic_submesh_signatures=mesh_asset_pipeline._magnetic_submesh_signatures(
                frozen_mesh,
                [{"geometry_name": "film", "marker": 1}],
            ),
        )
        air_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, -1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([7], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 99, 99, 99], dtype=np.int32),
        )

        merged = mesh_asset_pipeline._merge_frozen_magnetic_submesh_with_air_mesh(
            payload,
            air_mesh,
        )

        np.testing.assert_array_equal(merged.nodes[: frozen_mesh.n_nodes], frozen_mesh.nodes)
        np.testing.assert_array_equal(merged.elements[: frozen_mesh.n_elements], frozen_mesh.elements)
        np.testing.assert_array_equal(merged.element_markers, np.asarray([1, 0], dtype=np.int32))
        np.testing.assert_array_equal(merged.elements[1], np.asarray([0, 1, 2, 4], dtype=np.int32))
        self.assertEqual(merged.n_nodes, 5)
        self.assertEqual(merged.n_elements, 2)
        self.assertEqual(merged.n_boundary_faces, 7)
        merged_faces = [sorted(face.tolist()) for face in merged.boundary_faces]
        self.assertIn([0, 1, 2], merged_faces)
        self.assertEqual(
            int(np.count_nonzero(merged.boundary_markers == 10)),
            frozen_mesh.n_boundary_faces,
        )

    def test_generate_air_mesh_for_frozen_submesh_drops_periodic_pairs_without_kept_elements(self) -> None:
        frozen_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [10.0, 10.0, 10.0],
                    [11.0, 10.0, 10.0],
                    [10.0, 11.0, 10.0],
                    [10.0, 10.0, 11.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 10], dtype=np.int32),
        )
        payload = mesh_asset_pipeline.FrozenMagneticSubmeshPayload(
            mesh=frozen_mesh,
            region_markers=[{"geometry_name": "film", "marker": 1}],
            interface_facet_ordinals=np.arange(
                frozen_mesh.n_boundary_faces,
                dtype=np.int64,
            ),
            magnetic_submesh_signatures=[],
        )
        generated = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [2.0, 0.0, 0.0],
                    [3.0, 0.0, 0.0],
                    [2.0, 1.0, 0.0],
                    [2.0, 0.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3], [4, 5, 6, 7]], dtype=np.int32),
            element_markers=np.asarray([0, 1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [4, 5, 6],
                    [4, 5, 7],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([99, 99, 99, 99], dtype=np.int32),
            periodic_boundary_pairs=[
                {"pair_id": "x_faces", "marker_a": 21, "marker_b": 22},
            ],
            periodic_node_pairs=[
                {"pair_id": "x_faces", "node_a": 0, "node_b": 1},
                {"pair_id": "x_faces", "node_a": 4, "node_b": 5},
            ],
        )

        with patch(
            "fullmag.meshing.asset_pipeline.generate_mesh_from_file",
            return_value=generated,
        ):
            air_mesh = mesh_asset_pipeline._generate_air_mesh_for_frozen_magnetic_submesh(
                frozen=payload,
                geometries=[fm.Box(size=(1.0, 1.0, 1.0), name="film")],
                hints=fm.FEM(order=1, hmax=1.0),
                airbox=AirboxOptions(size=(4.0, 4.0, 4.0), center=(0.0, 0.0, 0.0)),
                mesh_workflow={"mesh_options": {"periodic_pair_ids": ["x_faces"]}},
                per_object_recipes=None,
                object_regions=None,
            )

        self.assertEqual(
            air_mesh.periodic_node_pairs,
            [{"pair_id": "x_faces", "node_a": 0, "node_b": 1}],
        )
        self.assertEqual(
            air_mesh.periodic_boundary_pairs,
            [{"pair_id": "x_faces", "marker_a": 21, "marker_b": 22}],
        )

    def test_generated_frozen_magnetic_submesh_mode_merges_prebuilt_air_mesh(self) -> None:
        film = fm.Box(size=(200e-9, 200e-9, 10e-9), name="film")
        frozen_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 10], dtype=np.int32),
        )
        air_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, -1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 2, 1, 3]], dtype=np.int32),
            element_markers=np.asarray([7], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 99, 99, 99], dtype=np.int32),
        )

        with tempfile.TemporaryDirectory() as tmp_dir:
            frozen_path = Path(tmp_dir) / "frozen_film.npz"
            air_path = Path(tmp_dir) / "air_mesh.npz"
            frozen_mesh.save(frozen_path)
            air_mesh.save(air_path)
            merged, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                [film],
                fm.FEM(order=1, hmax=20e-9),
                study_universe={
                    "mode": "manual",
                    "size": [400e-9, 400e-9, 180e-9],
                    "center": [0.0, 0.0, 0.0],
                },
                mesh_workflow={
                    "domain_mesh_mode": "generated_frozen_magnetic_submesh",
                    "frozen_magnetic_submesh_source": {
                        "mesh_source": str(frozen_path),
                        "air_mesh_source": str(air_path),
                        "region_markers": [
                            {"geometry_name": "film", "marker": 1},
                        ],
                    },
                },
            )

        np.testing.assert_array_equal(merged.nodes[: frozen_mesh.n_nodes], frozen_mesh.nodes)
        np.testing.assert_array_equal(merged.elements[: frozen_mesh.n_elements], frozen_mesh.elements)
        np.testing.assert_array_equal(merged.element_markers, np.asarray([1, 0], dtype=np.int32))
        self.assertEqual(region_markers, [{"geometry_name": "film", "marker": 1}])
        self.assertEqual(report.build_mode, "frozen_magnetic_submesh_merge")
        self.assertEqual(report.magnetic_submesh_signatures[0]["geometry_name"], "film")
        self.assertEqual(report.magnetic_submesh_signatures[0]["tetra_count"], 1)

    def test_generated_frozen_magnetic_submesh_mode_uses_air_mesh_generator_when_no_source(self) -> None:
        film = fm.Box(size=(200e-9, 200e-9, 10e-9), name="film")
        frozen_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 10], dtype=np.int32),
        )
        generated_air_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, -1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 2, 1, 3]], dtype=np.int32),
            element_markers=np.asarray([0], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 99, 99, 99], dtype=np.int32),
        )

        with tempfile.TemporaryDirectory() as tmp_dir:
            frozen_path = Path(tmp_dir) / "frozen_film.npz"
            frozen_mesh.save(frozen_path)
            with patch(
                "fullmag.meshing.asset_pipeline._generate_air_mesh_for_frozen_magnetic_submesh",
                return_value=generated_air_mesh,
            ) as generator:
                merged, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                    [film],
                    fm.FEM(order=1, hmax=20e-9),
                    study_universe={
                        "mode": "manual",
                        "size": [400e-9, 400e-9, 180e-9],
                        "center": [0.0, 0.0, 0.0],
                    },
                    mesh_workflow={
                        "domain_mesh_mode": "generated_frozen_magnetic_submesh",
                        "frozen_magnetic_submesh_source": {
                            "mesh_source": str(frozen_path),
                            "region_markers": [
                                {"geometry_name": "film", "marker": 1},
                            ],
                        },
                    },
                )

        self.assertEqual(generator.call_count, 1)
        self.assertEqual(generator.call_args.kwargs["frozen"].mesh.n_elements, 1)
        self.assertEqual(generator.call_args.kwargs["geometries"], [film])
        self.assertEqual(generator.call_args.kwargs["hints"].hmax, 20e-9)
        self.assertEqual(region_markers, [{"geometry_name": "film", "marker": 1}])
        np.testing.assert_array_equal(merged.element_markers, np.asarray([1, 0], dtype=np.int32))
        self.assertEqual(report.build_mode, "frozen_magnetic_submesh_merge")

    def test_generated_frozen_magnetic_submesh_mode_generates_air_mesh_from_frozen_boundary(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        film = fm.Box(size=(1.0, 1.0, 1.0), name="film")
        frozen_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=np.asarray(
                [
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 2, 3],
                ],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([10, 10, 10, 10], dtype=np.int32),
        )

        with tempfile.TemporaryDirectory() as tmp_dir:
            frozen_path = Path(tmp_dir) / "frozen_film.npz"
            frozen_mesh.save(frozen_path)
            merged, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                [film],
                fm.FEM(order=1, hmax=0.75),
                study_universe={
                    "mode": "manual",
                    "size": [4.0, 4.0, 4.0],
                    "center": [0.5, 0.5, 0.5],
                    "airbox_hmax": 1.0,
                },
                mesh_workflow={
                    "domain_mesh_mode": "generated_frozen_magnetic_submesh",
                    "frozen_magnetic_submesh_source": {
                        "mesh_source": str(frozen_path),
                        "region_markers": [
                            {"geometry_name": "film", "marker": 1},
                        ],
                    },
                    "mesh_options": {
                        "algorithm_3d": ALGO_3D_DELAUNAY,
                        "smoothing_steps": 0,
                        "optimize": None,
                    },
                },
            )

        np.testing.assert_array_equal(merged.nodes[: frozen_mesh.n_nodes], frozen_mesh.nodes)
        np.testing.assert_array_equal(merged.elements[: frozen_mesh.n_elements], frozen_mesh.elements)
        self.assertEqual(region_markers, [{"geometry_name": "film", "marker": 1}])
        self.assertEqual(report.build_mode, "frozen_magnetic_submesh_merge")
        self.assertGreater(int(np.count_nonzero(merged.element_markers == 0)), 0)
        self.assertEqual(int(np.count_nonzero(merged.element_markers == 1)), frozen_mesh.n_elements)
        self.assertGreater(merged.n_nodes, frozen_mesh.n_nodes)

    def test_frozen_domain_rejects_degenerate_air_before_reporting_success(self) -> None:
        faces = np.asarray([[0, 1, 2], [0, 1, 3], [0, 2, 3], [1, 2, 3]], dtype=np.int32)
        frozen = MeshData.from_legacy_tet4(
            nodes=np.asarray([[0, 0, 0], [100e-9, 0, 0], [0, 100e-9, 0],
                              [0, 0, 17.4e-9]], dtype=np.float64),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([1], dtype=np.int32),
            boundary_faces=faces,
            boundary_markers=np.full(4, 10, dtype=np.int32),
        )
        air = MeshData.from_legacy_tet4(
            nodes=np.asarray([[200e-9, 0, -20e-9], [300e-9, 0, -20e-9],
                              [200e-9, 0, 20e-9], [300e-9, 0, 20e-9]], dtype=np.float64),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([0], dtype=np.int32),
            boundary_faces=faces,
            boundary_markers=np.full(4, 99, dtype=np.int32),
        )
        with tempfile.TemporaryDirectory() as tmp_dir:
            frozen_path = Path(tmp_dir) / "frozen.npz"
            air_path = Path(tmp_dir) / "air.npz"
            frozen.save(frozen_path)
            air.save(air_path)
            with self.assertRaisesRegex(ValueError, "degenerate"):
                realize_fem_domain_mesh_asset_from_components_with_report(
                    [fm.Box(size=(100e-9, 100e-9, 17.4e-9), name="film")],
                    fm.FEM(order=1, hmax=40e-9),
                    study_universe={"mode": "manual", "size": [800e-9, 600e-9, 200e-9],
                                    "center": [0.0, 0.0, 0.0]},
                    mesh_workflow={
                        "domain_mesh_mode": "generated_frozen_magnetic_submesh",
                        "frozen_magnetic_submesh_source": {
                            "mesh_source": str(frozen_path), "air_mesh_source": str(air_path),
                            "region_markers": [{"geometry_name": "film", "marker": 1}],
                        },
                    },
                )

    def test_frozen_nanometre_film_survives_independent_airbox_extents(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        film = fm.Box(size=(400e-9, 200e-9, 17.4e-9), name="film")
        options = {"algorithm_3d": ALGO_3D_DELAUNAY, "smoothing_steps": 0, "optimize": "Gmsh"}
        compact = [800e-9, 600e-9, 200e-9]
        baseline, markers, _ = realize_fem_domain_mesh_asset_from_components_with_report(
            [film], fm.FEM(order=1, hmax=40e-9),
            study_universe={"mode": "manual", "size": compact,
                            "center": [0.0, 0.0, 0.0], "airbox_hmax": 120e-9},
            mesh_workflow={"mesh_options": options},
        )
        frozen = mesh_asset_pipeline._extract_frozen_magnetic_submesh(
            baseline, markers, geometry_name="film",
        )
        frozen.mesh.validate_strict()
        counts = []
        with tempfile.TemporaryDirectory() as tmp_dir:
            source = Path(tmp_dir) / "frozen_nanometre_film.npz"
            frozen.mesh.save(source)
            for size in (compact, [1000e-9, 800e-9, 300e-9]):
                with self.subTest(airbox_size_m=size):
                    mesh, _, report = realize_fem_domain_mesh_asset_from_components_with_report(
                        [film], fm.FEM(order=1, hmax=40e-9),
                        study_universe={"mode": "manual", "size": size,
                                        "center": [0.0, 0.0, 0.0], "airbox_hmax": 120e-9},
                        mesh_workflow={
                            "domain_mesh_mode": "generated_frozen_magnetic_submesh",
                            "frozen_magnetic_submesh_source": {
                                "mesh_source": str(source), "region_markers": frozen.region_markers,
                            },
                            "mesh_options": options,
                        },
                    )
                    mesh.validate_strict()
                    self.assertEqual(
                        mesh.nodes[:frozen.mesh.n_nodes].tobytes(), frozen.mesh.nodes.tobytes(),
                    )
                    self.assertEqual(
                        mesh.cell_nodes[:len(frozen.mesh.cell_nodes)].tobytes(),
                        frozen.mesh.cell_nodes.tobytes(),
                    )
                    np.testing.assert_array_equal(
                        mesh.cell_offsets[:frozen.mesh.n_elements + 1], frozen.mesh.cell_offsets,
                    )
                    np.testing.assert_array_equal(
                        mesh.element_markers[:frozen.mesh.n_elements], frozen.mesh.element_markers,
                    )
                    self.assertEqual(
                        report.to_dict()["magnetic_submesh_signatures"],
                        frozen.magnetic_submesh_signatures,
                    )
                    self.assertGreater(mesh.n_elements, frozen.mesh.n_elements)
                    counts.append(mesh.n_elements)
        self.assertEqual(len(counts), 2)
        self.assertNotEqual(counts[0], counts[1])

    def test_generated_frozen_magnetic_submesh_keeps_magnetic_prefix_stable_across_airbox_sizes(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        film = fm.Box(size=(1.0, 1.0, 1.0), name="film")
        baseline_mesh, baseline_markers, _baseline_report = realize_fem_domain_mesh_asset_from_components_with_report(
            [film],
            fm.FEM(order=1, hmax=0.75),
            study_universe={
                "mode": "manual",
                "size": [4.0, 4.0, 4.0],
                "center": [0.0, 0.0, 0.0],
                "airbox_hmax": 1.0,
            },
            mesh_workflow={
                "mesh_options": {
                    "algorithm_3d": ALGO_3D_DELAUNAY,
                    "smoothing_steps": 0,
                    "optimize": None,
                },
            },
        )
        frozen_payload = mesh_asset_pipeline._extract_frozen_magnetic_submesh(
            baseline_mesh,
            baseline_markers,
            geometry_name="film",
        )

        def _build_with_airbox_size(size: float, mesh_path: Path) -> tuple[MeshData, dict[str, object]]:
            mesh, _markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                [film],
                fm.FEM(order=1, hmax=0.75),
                study_universe={
                    "mode": "manual",
                    "size": [size, size, size],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 1.0,
                },
                mesh_workflow={
                    "domain_mesh_mode": "generated_frozen_magnetic_submesh",
                    "frozen_magnetic_submesh_source": {
                        "mesh_source": str(mesh_path),
                        "region_markers": frozen_payload.region_markers,
                    },
                    "mesh_options": {
                        "algorithm_3d": ALGO_3D_DELAUNAY,
                        "smoothing_steps": 0,
                        "optimize": None,
                    },
                },
            )
            signature = dict(report.to_dict()["magnetic_submesh_signatures"][0])  # type: ignore[index]
            return mesh, signature

        with tempfile.TemporaryDirectory() as tmp_dir:
            frozen_path = Path(tmp_dir) / "frozen_film.npz"
            frozen_payload.mesh.save(frozen_path)
            compact_mesh, compact_signature = _build_with_airbox_size(4.0, frozen_path)
            padded_mesh, padded_signature = _build_with_airbox_size(4.1, frozen_path)

        frozen_n_nodes = frozen_payload.mesh.n_nodes
        frozen_n_elements = frozen_payload.mesh.n_elements
        np.testing.assert_array_equal(
            compact_mesh.nodes[:frozen_n_nodes],
            frozen_payload.mesh.nodes,
        )
        np.testing.assert_array_equal(
            padded_mesh.nodes[:frozen_n_nodes],
            frozen_payload.mesh.nodes,
        )
        np.testing.assert_array_equal(
            compact_mesh.elements[:frozen_n_elements],
            frozen_payload.mesh.elements,
        )
        np.testing.assert_array_equal(
            padded_mesh.elements[:frozen_n_elements],
            frozen_payload.mesh.elements,
        )
        self.assertEqual(compact_signature, padded_signature)
        self.assertEqual(
            compact_signature["digest"],
            frozen_payload.magnetic_submesh_signatures[0]["digest"],
        )

    def test_component_aware_fallback_rebuilds_bounds_fields_for_local_hmax(self) -> None:
        left = fm.Box(size=(1.0, 1.0, 1.0), name="left")
        right = fm.Box(size=(1.0, 1.0, 1.0), name="right").translate((2.0, 0.0, 0.0))

        shared_domain_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [-0.5, -0.5, -0.5],
                    [0.5, -0.5, -0.5],
                    [-0.5, 0.5, -0.5],
                    [-0.5, -0.5, 0.5],
                    [1.5, -0.5, -0.5],
                    [2.5, -0.5, -0.5],
                    [1.5, 0.5, -0.5],
                    [1.5, -0.5, 0.5],
                    [-2.0, -2.0, -2.0],
                    [4.0, -2.0, -2.0],
                    [-2.0, 2.0, -2.0],
                    [-2.0, -2.0, 2.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 3],
                    [4, 5, 6, 7],
                    [8, 9, 10, 11],
                ],
                dtype=np.int32,
            ),
            element_markers=np.asarray([1, 2, 3], dtype=np.int32),
            boundary_faces=np.asarray([[0, 1, 2], [4, 5, 6], [8, 9, 10]], dtype=np.int32),
            boundary_markers=np.asarray([10, 10, 99], dtype=np.int32),
        )

        class _FakeSurface:
            vertices = np.asarray(
                [
                    [-0.5, -0.5, -0.5],
                    [0.5, -0.5, -0.5],
                    [-0.5, 0.5, -0.5],
                    [-0.5, -0.5, 0.5],
                ],
                dtype=np.float64,
            )

            def copy(self) -> "_FakeSurface":
                return self

            def export(self, path: Path, *, file_type: str) -> None:
                assert file_type == "stl_ascii"
                path.write_text("solid fake\nendsolid fake\n", encoding="utf-8")

        fake_trimesh = type(
            "FakeTrimesh",
            (),
            {
                "util": type(
                    "Util",
                    (),
                    {"concatenate": staticmethod(lambda meshes: _FakeSurface())},
                )
            },
        )

        with patch(
            "fullmag.meshing._gmsh_occ.is_occ_compatible",
            return_value=False,
        ), patch(
            "fullmag.meshing.asset_pipeline._import_trimesh",
            return_value=fake_trimesh,
        ), patch(
            "fullmag.meshing.asset_pipeline._geometry_to_trimesh",
            return_value=_FakeSurface(),
        ), patch(
            "fullmag.meshing.asset_pipeline.generate_shared_domain_mesh_from_components",
            side_effect=Exception("component-aware failed"),
        ), patch(
            "fullmag.meshing.asset_pipeline._contains_points_in_geometry",
            side_effect=AssertionError("point containment fallback should not run"),
        ), patch(
            "fullmag.meshing.gmsh_bridge.generate_mesh_from_file",
            return_value=shared_domain_mesh,
        ) as generate_mesh_from_file:
            mesh, region_markers = realize_fem_domain_mesh_asset_from_components(
                [left, right],
                fm.FEM(order=1, hmax=100e-9),
                study_universe={
                    "mode": "manual",
                    "size": [8.0, 8.0, 8.0],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 120e-9,
                },
                mesh_workflow={
                    "per_geometry": [
                        {
                            "geometry": left.geometry_name,
                            "mode": "custom",
                            "hmax": "20e-9",
                        },
                    ],
                },
            )

        np.testing.assert_array_equal(mesh.element_markers, np.asarray([1, 2, 0], dtype=np.int32))
        self.assertEqual(region_markers[0], {"geometry_name": left.geometry_name, "marker": 1})
        self.assertEqual(region_markers[1], {"geometry_name": right.geometry_name, "marker": 2})
        self.assertEqual(generate_mesh_from_file.call_count, 1)
        fallback_options = generate_mesh_from_file.call_args.kwargs["options"]
        fallback_kinds = [field.get("kind") for field in fallback_options.size_fields]
        self.assertIn("Box", fallback_kinds)
        self.assertNotIn("BoundsSurfaceThreshold", fallback_kinds)
        self.assertNotIn("ComponentVolumeConstant", fallback_kinds)
        self.assertNotIn("InterfaceShellThreshold", fallback_kinds)
        self.assertNotIn("TransitionShellThreshold", fallback_kinds)

    def test_realize_fem_domain_mesh_asset_emits_partition_summary(self) -> None:
        left = fm.Box(size=(1.0, 1.0, 1.0), name="left")
        right = fm.Box(size=(1.0, 1.0, 1.0), name="right").translate((2.0, 0.0, 0.0))

        shared_domain_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [-0.5, -0.5, -0.5],
                    [0.5, -0.5, -0.5],
                    [-0.5, 0.5, -0.5],
                    [-0.5, -0.5, 0.5],
                    [1.5, -0.5, -0.5],
                    [2.5, -0.5, -0.5],
                    [1.5, 0.5, -0.5],
                    [1.5, -0.5, 0.5],
                    [-2.0, -2.0, -2.0],
                    [4.0, -2.0, -2.0],
                    [-2.0, 2.0, -2.0],
                    [-2.0, -2.0, 2.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [
                    [0, 1, 2, 3],
                    [4, 5, 6, 7],
                    [0, 1, 2, 11],
                ],
                dtype=np.int32,
            ),
            element_markers=np.asarray([1, 2, 3], dtype=np.int32),
            boundary_faces=np.asarray([[0, 1, 2], [4, 5, 6], [8, 9, 10]], dtype=np.int32),
            boundary_markers=np.asarray([10, 10, 99], dtype=np.int32),
        )

        class _FakeSurface:
            vertices = np.asarray(
                [
                    [-0.5, -0.5, -0.5],
                    [0.5, -0.5, -0.5],
                    [-0.5, 0.5, -0.5],
                    [-0.5, -0.5, 0.5],
                ],
                dtype=np.float64,
            )

            def copy(self) -> "_FakeSurface":
                return self

            def export(self, _path: Path, *, file_type: str) -> None:
                assert file_type == "stl_ascii"
                return None

        fake_trimesh = type(
            "FakeTrimesh",
            (),
            {
                "util": type(
                    "Util",
                    (),
                    {"concatenate": staticmethod(lambda meshes: _FakeSurface())},
                )
            },
        )

        stderr = io.StringIO()
        with patch.dict(os.environ, {"FULLMAG_PROGRESS": "1"}, clear=False), contextlib.redirect_stderr(stderr), patch(
            "fullmag.meshing._gmsh_occ.is_occ_compatible",
            return_value=False,
        ), patch(
            "fullmag.meshing.asset_pipeline._import_trimesh",
            return_value=fake_trimesh,
        ), patch(
            "fullmag.meshing.asset_pipeline._geometry_to_trimesh",
            return_value=_FakeSurface(),
        ), patch(
            "fullmag.meshing.asset_pipeline.generate_shared_domain_mesh_from_components",
            side_effect=RuntimeError("fixture exercises the legacy mesh fake"),
        ) as generate_component_mesh, patch(
            "fullmag.meshing.gmsh_bridge.generate_mesh_from_file",
            return_value=shared_domain_mesh,
        ), patch(
            "fullmag.meshing.asset_pipeline._contains_points_in_geometry",
            side_effect=AssertionError("point containment fallback should not run"),
        ):
            realize_fem_domain_mesh_asset(
                [left, right],
                fm.FEM(order=1, hmax=0.1),
                study_universe={"mode": "manual", "size": [8.0, 8.0, 8.0], "center": [0.0, 0.0, 0.0]},
            )

        generate_component_mesh.assert_called_once()
        output = stderr.getvalue()
        self.assertIn("Total mesh: 3 tetrahedra, 12 nodes, 3 boundary faces", output)
        self.assertIn(
            "Mesh partition check: 3/3 tetrahedra covered by mutually exclusive region markers",
            output,
        )
        self.assertIn("Mesh part airbox: 1 tetrahedra, 4 nodes", output)
        self.assertIn("requested maximum element size:", output)
        self.assertIn("characteristic size:", output)
        self.assertEqual(output.count("size bins:"), 3)
        self.assertIn("edge span:", output)
        self.assertIn("Mesh part left: 1 tetrahedra, 4 nodes", output)
        self.assertIn(
            "Mesh node sharing left: shared_with_airbox=3, object_only=1, airbox_only=1",
            output,
        )
        self.assertIn("Mesh part right", output)
        self.assertIn(
            "shared_with_airbox=0, object_only=4, airbox_only=4",
            output,
        )
        self.assertIn("1 tetrahedra, 4 nodes", output)

    def test_node_indices_for_mixed_element_mask_uses_csr_connectivity(self) -> None:
        mesh = MeshData(
            nodes=np.zeros((9, 3), dtype=np.float64),
            cell_types=np.asarray(["prism6", "pyramid5", "tet4"], dtype=np.str_),
            cell_offsets=np.asarray([0, 6, 11, 15], dtype=np.int64),
            cell_nodes=np.asarray(
                [0, 1, 2, 3, 4, 5, 2, 3, 4, 6, 7, 0, 1, 2, 8],
                dtype=np.int32,
            ),
            element_markers=np.asarray([1, 0, 0], dtype=np.int32),
            facet_types=np.asarray([], dtype=np.str_),
            facet_roles=np.asarray([], dtype=np.str_),
            facet_offsets=np.asarray([0], dtype=np.int64),
            facet_nodes=np.asarray([], dtype=np.int32),
            boundary_markers=np.asarray([], dtype=np.int32),
            cell_global_ordinals=np.arange(3, dtype=np.int64),
            facet_global_ordinals=np.asarray([], dtype=np.int64),
        )

        np.testing.assert_array_equal(
            _node_indices_for_element_mask(
                mesh,
                np.asarray([True, False, True], dtype=np.bool_),
            ),
            np.asarray([0, 1, 2, 3, 4, 5, 8], dtype=np.int64),
        )

        class _NoPerElementAccess:
            n_elements = mesh.n_elements
            cell_offsets = mesh.cell_offsets
            cell_nodes = mesh.cell_nodes

            def cell_node_ids(self, _index: int) -> None:
                raise AssertionError("mixed CSR node lookup must not iterate per element")

        np.testing.assert_array_equal(
            _node_indices_for_element_mask(
                _NoPerElementAccess(),
                np.asarray([True, True, False], dtype=np.bool_),
            ),
            np.asarray([0, 1, 2, 3, 4, 5, 6, 7], dtype=np.int64),
        )

    def test_mesh_build_failed_event_reports_latest_explicit_phase(self) -> None:
        geometry = fm.Box(size=(1.0, 1.0, 1.0), name="magnet")

        with patch(
            "fullmag.meshing.asset_pipeline.emit_progress_event"
        ) as emit_event, patch(
            "fullmag.meshing.asset_pipeline.generate_mesh",
            side_effect=RuntimeError("native mesher failed"),
        ):
            with self.assertRaisesRegex(RuntimeError, "native mesher failed"):
                realize_fem_domain_mesh_asset(
                    [geometry],
                    fm.FEM(order=1, hmax=0.1),
                    study_universe={
                        "mode": "manual",
                        "size": [4.0, 4.0, 4.0],
                        "center": [0.0, 0.0, 0.0],
                    },
                    mesh_workflow={"single_geometry_occ_direct": True},
                )

        events = [call.args[0] for call in emit_event.call_args_list]
        failed_event = next(event for event in events if event["kind"] == "mesh_build_failed")
        self.assertEqual(failed_event["phase"], "meshing")
        emitted_phases = [
            event["phase"] for event in events if event["kind"] == "mesh_build_phase"
        ]
        self.assertEqual(emitted_phases[-1], failed_event["phase"])

    def test_mixed_mesh_build_failed_event_preserves_rejection_evidence(self) -> None:
        geometry = fm.Box(size=(1.0, 1.0, 0.1), name="magnet")

        with patch(
            "fullmag.meshing.asset_pipeline.emit_progress_event"
        ) as emit_event, patch(
            "fullmag.meshing.asset_pipeline.generate_mesh",
            side_effect=RuntimeError("resolved 2 layers"),
        ):
            with self.assertRaisesRegex(RuntimeError, "resolved 2 layers"):
                realize_fem_domain_mesh_asset(
                    [geometry],
                    fm.FEM(order=1, hmax=0.1),
                    study_universe={
                        "mode": "manual",
                        "size": [4.0, 4.0, 4.0],
                        "center": [0.0, 0.0, 0.0],
                    },
                    mesh_workflow={
                        "per_geometry": [{
                            "geometry": "magnet",
                            "mode": "custom",
                            "hmax": 0.1,
                            "maximum_element_size": 0.1,
                            "order": 1,
                            "mesh_strategy": "swept_prism",
                            "through_thickness_elements": 1,
                            "through_thickness_distribution": "fixed",
                            "sweep_face_meshing": "triangular",
                            "topology": "prismatic",
                            "sweep_direction": "auto",
                            "element_family": "prism",
                            "transition_policy": "pyramid_to_tetrahedra",
                            "exact_layer_count": True,
                        }],
                    },
                )

        failed_event = next(
            call.args[0]
            for call in emit_event.call_args_list
            if call.args[0]["kind"] == "mesh_build_failed"
        )
        self.assertEqual(
            failed_event["mixed_layer_topology_rejection"],
            {
                "schema_version": "mixed_layer_topology_rejection.v1",
                "certificate_status": "rejected",
                "requested_layer_count": 1,
                "rejection_reason": "resolved 2 layers",
            },
        )

    def test_mesh_build_failed_event_reports_postprocessing_failure_once(self) -> None:
        geometry = fm.Box(size=(1.0, 1.0, 1.0), name="magnet")
        failure = RuntimeError("postprocessing failed")

        with patch(
            "fullmag.meshing.asset_pipeline.emit_progress_event"
        ) as emit_event, patch(
            "fullmag.meshing.asset_pipeline.generate_mesh",
            return_value=object(),
        ), patch(
            "fullmag.meshing.asset_pipeline._drop_degenerate_tetrahedra",
            side_effect=failure,
        ):
            with self.assertRaises(RuntimeError) as raised:
                realize_fem_domain_mesh_asset(
                    [geometry],
                    fm.FEM(order=1, hmax=0.1),
                    study_universe={
                        "mode": "manual",
                        "size": [4.0, 4.0, 4.0],
                        "center": [0.0, 0.0, 0.0],
                    },
                    mesh_workflow={"single_geometry_occ_direct": True},
                )

        self.assertIs(raised.exception, failure)
        failed_events = [
            call.args[0]
            for call in emit_event.call_args_list
            if call.args[0]["kind"] == "mesh_build_failed"
        ]
        self.assertEqual(len(failed_events), 1)
        self.assertEqual(failed_events[0]["phase"], "postprocessing")

    def test_element_metric_summary_reports_thirty_characteristic_size_bins(self) -> None:
        scales = np.asarray([1.0, 1.5, 2.0, 3.0, 5.0, 8.0], dtype=np.float64)
        nodes: list[list[float]] = []
        elements: list[list[int]] = []
        for index, scale in enumerate(scales):
            base = len(nodes)
            offset = float(index) * 20.0
            nodes.extend(
                [
                    [offset, 0.0, 0.0],
                    [offset + float(scale), 0.0, 0.0],
                    [offset, float(scale), 0.0],
                    [offset, 0.0, float(scale)],
                ]
            )
            elements.append([base, base + 1, base + 2, base + 3])

        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(nodes, dtype=np.float64),
            elements=np.asarray(elements, dtype=np.int32),
            element_markers=np.ones(len(elements), dtype=np.int32),
            boundary_faces=np.empty((0, 3), dtype=np.int32),
            boundary_markers=np.empty((0,), dtype=np.int32),
        )

        metrics = _element_metric_summary_for_mask(
            mesh,
            np.ones(len(elements), dtype=bool),
        )

        self.assertIsNotNone(metrics)
        bins = metrics["characteristic_size_bins"]
        self.assertEqual(len(bins), 30)
        self.assertEqual(sum(count for _start, _end, count in bins), len(elements))

    def test_normalize_gmsh_log_line_keeps_useful_progress(self) -> None:
        self.assertEqual(
            _normalize_gmsh_log_line("Info: [ 40%] Meshing surface 3 (Plane, Frontal-Delaunay)"),
            "Gmsh: [ 40%] Meshing surface 3 (Plane, Frontal-Delaunay)",
        )
        self.assertEqual(
            _normalize_gmsh_log_line("Info: Tetrahedrizing 737 nodes..."),
            "Gmsh: Tetrahedrizing 737 nodes...",
        )
        self.assertIsNone(_normalize_gmsh_log_line("Info: Meshing curve 3 (Line)"))

    def test_format_gmsh_heartbeat_reports_indeterminate_activity_without_fake_percent(self) -> None:
        self.assertEqual(
            _format_gmsh_heartbeat(
                85.7,
                "Gmsh: Tetrahedrizing 737 nodes...",
                backend_idle_s=12.3,
            ),
            "Gmsh: meshing active (generating 3D mesh; 85.7s elapsed; "
            "no detailed backend update for 12.3s; last: Tetrahedrizing 737 nodes...)",
        )

    def test_format_gmsh_heartbeat_reports_when_backend_has_not_emitted_detail(self) -> None:
        self.assertEqual(
            _format_gmsh_heartbeat(5.0, backend_idle_s=5.0),
            "Gmsh: meshing active (generating 3D mesh; 5.0s elapsed; "
            "no detailed backend update yet)",
        )

    def test_gmsh_heartbeat_interval_backs_off_during_long_quiet_meshing(self) -> None:
        self.assertEqual(_gmsh_heartbeat_interval(5.0, 5.0), 5.0)
        self.assertEqual(_gmsh_heartbeat_interval(30.0, 5.0), 15.0)
        self.assertEqual(_gmsh_heartbeat_interval(120.0, 5.0), 30.0)
        self.assertEqual(_gmsh_heartbeat_interval(300.0, 60.0), 60.0)

    def test_gmsh_progress_logger_reads_native_log_only_after_generation_on_owner(self) -> None:
        owner = threading.get_ident()
        active = threading.Event()
        heartbeat = threading.Event()
        calls: list[tuple[str, int, bool]] = []

        class _FakeLogger:
            def start(self) -> None:
                calls.append(("start", threading.get_ident(), active.is_set()))

            def get(self) -> list[str]:
                calls.append(("get", threading.get_ident(), active.is_set()))
                return []

            def stop(self) -> None:
                calls.append(("stop", threading.get_ident(), active.is_set()))

        progress = _GmshProgressLogger(
            SimpleNamespace(logger=_FakeLogger()),
            poll_interval_s=0.01,
            heartbeat_interval_s=0.01,
        )
        with patch("fullmag.meshing._gmsh_infra.emit_progress", side_effect=lambda _: heartbeat.set()):
            with progress:
                active.set()
                try:
                    self.assertTrue(heartbeat.wait(5), "Python heartbeat must run during native generation")
                finally:
                    active.clear()
        self.assertEqual([call[0] for call in calls], ["start", "get", "stop"])
        self.assertTrue(all(thread_id == owner and not generating for _, thread_id, generating in calls))
        self.assertFalse(progress._thread.is_alive())

    def test_gmsh_progress_logger_waits_for_blocked_observer_before_native_cleanup(self) -> None:
        emitting = threading.Event()
        release = threading.Event()
        stopped = threading.Event()
        cleanup_observations: list[bool] = []

        class _FakeLogger:
            def start(self) -> None:
                pass

            def get(self) -> list[str]:
                return []

            def stop(self) -> None:
                stopped.set()

        progress = _GmshProgressLogger(
            SimpleNamespace(logger=_FakeLogger()),
            poll_interval_s=0.01,
            heartbeat_interval_s=0.01,
        )

        def blocked_sink(_: str) -> None:
            emitting.set()
            if not release.wait(5):
                raise RuntimeError("test heartbeat release timed out")

        def unblock_after_cleanup_check() -> None:
            try:
                if progress._stop.wait(5):
                    # Longer than the historical minimum join timeout (0.5s).
                    cleanup_observations.append(stopped.wait(0.75))
            finally:
                release.set()

        releaser = threading.Thread(target=unblock_after_cleanup_check)
        releaser.start()
        try:
            with patch("fullmag.meshing._gmsh_infra.emit_progress", side_effect=blocked_sink):
                with progress:
                    self.assertTrue(emitting.wait(5), "observer must reach the blocked sink")
        finally:
            release.set()
            progress._stop.set()
            releaser.join(timeout=5)
        self.assertEqual(cleanup_observations, [False])
        self.assertTrue(stopped.is_set())
        self.assertFalse(progress._thread.is_alive())
        self.assertFalse(releaser.is_alive())

    def test_gmsh_progress_logger_does_not_age_last_detail_from_filtered_noise(self) -> None:
        class _FakeLogger:
            @staticmethod
            def get() -> list[str]:
                return ["Info: Meshing curve 3 (Line)"]

        class _FakeGmsh:
            logger = _FakeLogger()

        progress = _GmshProgressLogger(_FakeGmsh())
        progress._last_detail_at = 10.0
        with patch("fullmag.meshing._gmsh_infra.time.monotonic", return_value=20.0):
            self.assertFalse(progress._flush())
        self.assertEqual(progress._last_detail_at, 10.0)

    def test_gmsh_progress_logger_reports_telemetry_failure_once(self) -> None:
        class _FailingLogger:
            @staticmethod
            def get() -> list[str]:
                raise RuntimeError("logger unavailable")

        class _FakeGmsh:
            logger = _FailingLogger()

        progress = _GmshProgressLogger(_FakeGmsh())
        with patch("fullmag.meshing._gmsh_infra.emit_progress") as emit:
            self.assertFalse(progress._flush())
            self.assertFalse(progress._flush())
        emit.assert_called_once_with(
            "Gmsh telemetry warning: failed to read native progress log "
            "(logger unavailable); mesh progress is indeterminate"
        )

    def test_resolve_gmsh_thread_count_prefers_env_override(self) -> None:
        with patch.dict(os.environ, {"FULLMAG_GMSH_THREADS": "6"}, clear=False):
            self.assertEqual(_resolve_gmsh_thread_count(2), 6)

    def test_resolve_gmsh_thread_count_forces_single_thread_under_mpi_even_with_cpu_threads(self) -> None:
        with patch.dict(
            os.environ,
            {
                "FULLMAG_GMSH_THREADS": "",
                "FULLMAG_CPU_THREADS": "4",
                "FULLMAG_MPI_BATCH": "1",
                "OMPI_COMM_WORLD_SIZE": "1",
            },
            clear=False,
        ):
            self.assertEqual(_resolve_gmsh_thread_count(4), 1)
        with patch.dict(
            os.environ,
            {
                "FULLMAG_GMSH_THREADS": "",
                "FULLMAG_CPU_THREADS": "4",
                "FULLMAG_MPI_BATCH": "",
                "OMPI_COMM_WORLD_SIZE": "4",
            },
            clear=False,
        ):
            self.assertEqual(_resolve_gmsh_thread_count(4), 1)
        with patch.dict(
            os.environ,
            {
                "FULLMAG_GMSH_THREADS": "2",
                "FULLMAG_CPU_THREADS": "4",
                "FULLMAG_MPI_BATCH": "1",
            },
            clear=False,
        ):
            self.assertEqual(_resolve_gmsh_thread_count(4), 2)

    def test_configure_gmsh_threads_sets_parallel_options(self) -> None:
        class _FakeOption:
            def __init__(self) -> None:
                self.values: dict[str, float] = {}

            def setNumber(self, name: str, value: float) -> None:
                self.values[name] = value

        class _FakeGmsh:
            def __init__(self) -> None:
                self.option = _FakeOption()

        fake = _FakeGmsh()
        with patch.dict(
            os.environ,
            {"FULLMAG_GMSH_THREADS": "", "FULLMAG_CPU_THREADS": ""},
            clear=False,
        ):
            actual = _configure_gmsh_threads(fake, requested_threads=4)
        self.assertEqual(actual, 4)
        self.assertEqual(fake.option.values["General.NumThreads"], 4)
        self.assertEqual(fake.option.values["Mesh.MaxNumThreads1D"], 4)
        self.assertEqual(fake.option.values["Mesh.MaxNumThreads2D"], 4)
        self.assertEqual(fake.option.values["Mesh.MaxNumThreads3D"], 4)


class SizeFieldDataTests(unittest.TestCase):
    """Tests for the SizeFieldData dataclass (E5 adaptive remeshing)."""

    def test_valid_construction(self) -> None:
        coords = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]], dtype=np.float64)
        h = np.array([0.1, 0.2, 0.15, 0.3], dtype=np.float64)
        sf = SizeFieldData(node_coords=coords, h_values=h)
        self.assertEqual(sf.node_coords.shape, (4, 3))
        self.assertEqual(sf.h_values.shape, (4,))

    def test_casts_to_float64(self) -> None:
        coords = np.array([[0, 0, 0]], dtype=np.float32)
        h = np.array([0.5], dtype=np.float32)
        sf = SizeFieldData(node_coords=coords, h_values=h)
        self.assertEqual(sf.node_coords.dtype, np.float64)
        self.assertEqual(sf.h_values.dtype, np.float64)

    def test_rejects_wrong_coords_shape(self) -> None:
        with self.assertRaisesRegex(ValueError, "node_coords"):
            SizeFieldData(
                node_coords=np.array([[0, 0], [1, 0]]),
                h_values=np.array([0.1, 0.2]),
            )

    def test_rejects_mismatched_lengths(self) -> None:
        with self.assertRaisesRegex(ValueError, "h_values"):
            SizeFieldData(
                node_coords=np.array([[0, 0, 0], [1, 0, 0]]),
                h_values=np.array([0.1]),
            )

    def test_rejects_nonpositive_h(self) -> None:
        with self.assertRaisesRegex(ValueError, "positive"):
            SizeFieldData(
                node_coords=np.array([[0, 0, 0]]),
                h_values=np.array([0.0]),
            )
        with self.assertRaisesRegex(ValueError, "positive"):
            SizeFieldData(
                node_coords=np.array([[0, 0, 0], [1, 0, 0]]),
                h_values=np.array([0.1, -0.5]),
            )


# ---------------------------------------------------------------------------
# Commit 7 — acceptance tests for COMSOL-like mesh field stack
# ---------------------------------------------------------------------------

class FieldStackAcceptanceTests(unittest.TestCase):
    """Tests validating per-object, interface, and transition field builders."""

    def test_object_bulk_field_emitted_when_hmax_finer_than_default(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        right = fm.Box(3.0, 2.0, 2.0, name="right")
        fields = _build_object_bulk_fields(
            [left, right],
            default_hmax=20e-9,
            override_by_name={
                "left": {"bulk_hmax": "8e-9"},
                "right": {"bulk_hmax": "25e-9"},  # coarser than default — skip
            },
        )
        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "Box")
        self.assertAlmostEqual(fields[0]["params"]["VIn"], 8e-9)

    def test_object_bulk_field_component_aware_uses_component_kind(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_object_bulk_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={"left": {"bulk_hmax": "5e-9"}},
            component_aware=True,
        )
        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "ComponentVolumeConstant")
        self.assertEqual(fields[0]["params"]["GeometryName"], "left")
        self.assertAlmostEqual(fields[0]["params"]["VIn"], 5e-9)

    def test_legacy_numeric_alias_does_not_override_explicit_zero_disable(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_object_bulk_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={"left": {"bulk_hmax": 0.0, "hmax": 5e-9}},
            component_aware=True,
        )

        self.assertEqual(fields, [])

    def test_object_core_legacy_alias_does_not_override_explicit_zero_disable(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_field_stack(
            [left],
            default_hmax=20e-9,
            per_geometry=[
                {
                    "geometry": "left",
                    "size_fields": [
                        {
                            "kind": "ObjectCoreRelaxation",
                            "params": {
                                "core_maximum_element_size": 0.0,
                                "core_hmax": 5e-9,
                                "surface_maximum_element_size": 1e-9,
                                "surface_distance": 6e-9,
                            },
                        }
                    ],
                }
            ],
            component_aware=True,
        )

        self.assertFalse(
            any(
                isinstance(field.get("params"), dict)
                and field["params"].get("Source") == "ObjectCoreRelaxation"
                for field in fields
            )
        )

    def test_object_core_rejects_fractional_sampling_without_truncation(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        with self.assertRaisesRegex(ValueError, "sampling_surface"):
            _build_field_stack(
                [left],
                default_hmax=20e-9,
                per_geometry=[
                    {
                        "geometry": "left",
                        "size_fields": [
                            {
                                "kind": "ObjectCoreRelaxation",
                                "params": {
                                    "core_maximum_element_size": 5e-9,
                                    "surface_maximum_element_size": 1e-9,
                                    "surface_distance": 6e-9,
                                    "sampling_surface": 2.5,
                                },
                            }
                        ],
                    }
                ],
                component_aware=True,
            )

    def test_interface_field_skipped_when_not_explicitly_set(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_interface_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={"left": {"bulk_hmax": "10e-9"}},
        )
        # Interface field is no longer auto-generated when user doesn't
        # explicitly set interface_hmax.
        self.assertEqual(len(fields), 0)

    def test_interface_field_explicit_params_override_defaults(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_interface_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={
                "left": {
                    "bulk_hmax": "10e-9",
                    "interface_hmax": "3e-9",
                    "interface_thickness": "15e-9",
                },
            },
        )
        self.assertEqual(len(fields), 1)
        self.assertAlmostEqual(fields[0]["params"]["SizeMin"], 3e-9)
        self.assertAlmostEqual(fields[0]["params"]["DistMin"], 15e-9)
        self.assertAlmostEqual(fields[0]["params"]["DistMax"], 18e-9)

    def test_interface_field_component_aware_uses_shell_kind(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_interface_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={"left": {"bulk_hmax": "8e-9", "interface_hmax": "4e-9"}},
            component_aware=True,
        )
        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "InterfaceShellThreshold")
        self.assertEqual(fields[0]["params"]["GeometryName"], "left")
        self.assertAlmostEqual(fields[0]["params"]["SizeMin"], 4e-9)

    def test_transition_field_requires_explicit_distance(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_transition_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={"left": {"bulk_hmax": "10e-9"}},
        )
        self.assertEqual(fields, [])

    def test_transition_field_explicit_distance_overrides_default(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_transition_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={
                "left": {
                    "bulk_hmax": "10e-9",
                    "transition_distance": "50e-9",
                },
            },
        )
        self.assertEqual(len(fields), 1)
        self.assertAlmostEqual(fields[0]["params"]["DistMax"], 50e-9)
        self.assertEqual(fields[0]["params"]["Source"], "transition_distance")

    def test_transition_field_preserves_explicit_interface_shell_before_ramp(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_transition_fields(
            [left],
            default_hmax=500e-9,
            override_by_name={
                "left": {
                    "bulk_hmax": "20e-9",
                    "interface_hmax": "2e-9",
                    "interface_thickness": "2e-9",
                    "transition_distance": "220e-9",
                    "transition_growth": "1.45",
                },
            },
            component_aware=True,
        )
        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "TransitionShellThreshold")
        self.assertAlmostEqual(fields[0]["params"]["SizeMin"], 2e-9)
        self.assertAlmostEqual(fields[0]["params"]["SizeMax"], 500e-9)
        self.assertAlmostEqual(fields[0]["params"]["DistMin"], 2e-9)
        self.assertAlmostEqual(fields[0]["params"]["DistMax"], 222e-9)
        self.assertAlmostEqual(fields[0]["params"]["GrowthRate"], 1.45)

    def test_transition_field_component_aware_uses_shell_kind(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_transition_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={
                "left": {
                    "bulk_hmax": "8e-9",
                    "transition_distance": "24e-9",
                }
            },
            component_aware=True,
        )
        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "TransitionShellThreshold")
        self.assertEqual(fields[0]["params"]["GeometryName"], "left")
        self.assertEqual(fields[0]["params"]["Grading"], "geometric")

    def test_object_core_relaxation_expands_to_supported_fields(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_field_stack(
            [left],
            default_hmax=20e-9,
            per_geometry=[
                {
                    "geometry": "left",
                    "size_fields": [
                        {
                            "kind": "ObjectCoreRelaxation",
                            "params": {
                                "core_maximum_element_size": 5e-9,
                                "surface_maximum_element_size": 1e-9,
                                "surface_distance": 6e-9,
                            },
                        }
                    ],
                }
            ],
            component_aware=True,
        )
        core_fields = [
            field
            for field in fields
            if isinstance(field.get("params"), dict)
            and field["params"].get("Source") == "ObjectCoreRelaxation"
        ]
        self.assertEqual(
            [field["kind"] for field in core_fields],
            ["ComponentVolumeConstant", "SurfaceDistanceThreshold", "EdgeDistanceThreshold"],
        )
        self.assertEqual(core_fields[0]["params"]["GeometryName"], "left")
        self.assertEqual(core_fields[1]["params"]["Sampling"], 20)
        self.assertEqual(core_fields[2]["params"]["Sampling"], 40)

    def test_mesh_control_wrappers_validate_and_emit_size_fields(self) -> None:
        field = fm.mesh.object_core_relaxation(
            "arch_waveguide",
            maximum_element_size=6e-9,
            surface_maximum_element_size=3e-9,
            surface_distance=8e-9,
            edge_maximum_element_size=1.8e-9,
            edge_distance=12e-9,
            sampling_surface=12,
            sampling_edge=24,
        )

        self.assertEqual(field["kind"], "ObjectCoreRelaxation")
        self.assertEqual(field["params"]["GeometryName"], "arch_waveguide")
        self.assertAlmostEqual(field["params"]["edge_maximum_element_size"], 1.8e-9)
        self.assertEqual(field["params"]["sampling_surface"], 12)
        self.assertEqual(field["params"]["sampling_edge"], 24)
        with self.assertRaisesRegex(
            ValueError,
            "edge_maximum_element_size must be <= surface_maximum_element_size",
        ):
            fm.mesh.object_core_relaxation(
                "arch_waveguide",
                maximum_element_size=6e-9,
                surface_maximum_element_size=3e-9,
                surface_distance=8e-9,
                edge_maximum_element_size=4e-9,
                edge_distance=12e-9,
            )

    def test_mesh_control_wrappers_emit_nearest_entity_selectors(self) -> None:
        surface = fm.mesh.nearest_surface_to_point(
            point=(50e-9, 0.0, 2.5e-9),
            geometry="free_layer",
        )
        curve = fm.mesh.nearest_curve_to_point(
            point=(50e-9, 20e-9, 2.5e-9),
            geometry="free_layer",
            count=2,
        )

        self.assertEqual(
            surface,
            {
                "kind": "nearest_surface_to_point",
                "geometry": "free_layer",
                "point": [50e-9, 0.0, 2.5e-9],
                "count": 1,
            },
        )
        self.assertEqual(curve["kind"], "nearest_curve_to_point")
        self.assertEqual(curve["point"], [50e-9, 20e-9, 2.5e-9])
        self.assertEqual(curve["count"], 2)

    def test_boundary_layers_accepts_semantic_selectors(self) -> None:
        surface = fm.mesh.nearest_surface_to_point(
            point=(50e-9, 0.0, 2.5e-9),
            geometry="free_layer",
        )
        controls = fm.mesh.boundary_layers(
            count=3,
            first_layer_thickness=1e-9,
            stretching=1.25,
            target_surface_tags=[11],
            target_surfaces=[surface],
        )

        self.assertEqual(controls["boundary_layer_count"], 3)
        self.assertEqual(controls["boundary_layer_target_surface_tags"], [11])
        self.assertEqual(controls["boundary_layer_target_surface_selectors"], [surface])

    def test_perimeter_refinement_fields_build_component_scoped_sub_boxes(self) -> None:
        left = fm.Box(10.0, 4.0, 1.0, name="left")
        fields = _build_perimeter_refinement_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={
                "left": {
                    "edge_hmax": "5e-9",
                    "edge_thickness": "1.0",
                    "corner_hmax": "3e-9",
                    "corner_extent": "0.75",
                },
            },
            component_aware=True,
        )
        self.assertEqual(len(fields), 10)
        self.assertTrue(all(field["kind"] == "ComponentRestrictedBox" for field in fields[:8]))
        self.assertEqual(fields[8]["kind"], "EdgeDistanceThreshold")
        self.assertEqual(fields[9]["kind"], "CornerDistanceThreshold")
        self.assertEqual(fields[0]["params"]["GeometryName"], "left")
        self.assertAlmostEqual(fields[0]["params"]["XMin"], -5.0)
        self.assertAlmostEqual(fields[0]["params"]["XMax"], -4.0)
        self.assertAlmostEqual(fields[2]["params"]["YMin"], -2.0)
        self.assertAlmostEqual(fields[2]["params"]["YMax"], -1.0)
        self.assertAlmostEqual(fields[4]["params"]["XMin"], -5.0)
        self.assertAlmostEqual(fields[4]["params"]["YMin"], -2.0)
        self.assertAlmostEqual(fields[4]["params"]["XMax"], -4.25)
        self.assertAlmostEqual(fields[4]["params"]["YMax"], -1.25)

    def test_flat_arch_perimeter_refinement_uses_component_scoped_sub_boxes(self) -> None:
        arch = fm.ArchWaveguide(
            length=10.0,
            width=4.0,
            height=1.0,
            arch_height=0.0,
            name="flat_arch",
        )
        fields = _build_perimeter_refinement_fields(
            [arch],
            default_hmax=20e-9,
            override_by_name={
                "flat_arch": {
                    "edge_hmax": "5e-9",
                    "edge_thickness": "1.0",
                    "corner_hmax": "3e-9",
                    "corner_extent": "0.75",
                },
            },
            component_aware=True,
        )

        self.assertEqual(len(fields), 4)
        body_fields = [
            field
            for field in fields
            if field["kind"] == "ComponentRestrictedRectangularPerimeter"
        ]
        self.assertEqual(len(body_fields), 2)
        self.assertEqual(body_fields[0]["params"]["GeometryName"], "flat_arch")
        self.assertEqual(body_fields[0]["params"]["Mode"], "edge")
        self.assertEqual(body_fields[0]["params"]["AxisA"], 0)
        self.assertEqual(body_fields[0]["params"]["AxisB"], 1)
        self.assertAlmostEqual(body_fields[0]["params"]["Extent"], 1.0)
        self.assertEqual(body_fields[1]["params"]["Mode"], "corner")
        self.assertAlmostEqual(body_fields[1]["params"]["Extent"], 0.75)
        self.assertEqual(fields[2]["kind"], "EdgeDistanceThreshold")
        self.assertEqual(fields[3]["kind"], "CornerDistanceThreshold")

    def test_flat_arch_perimeter_refinement_skips_body_no_op_fields(self) -> None:
        arch = fm.ArchWaveguide(
            length=10.0,
            width=4.0,
            height=1.0,
            arch_height=0.0,
            name="flat_arch",
        )
        fields = _build_perimeter_refinement_fields(
            [arch],
            default_hmax=1e-6,
            override_by_name={
                "flat_arch": {
                    "hmax": "40e-9",
                    "edge_hmax": "40e-9",
                    "edge_thickness": "40e-9",
                    "edge_transition_distance": "airbox_boundary",
                    "corner_hmax": "40e-9",
                    "corner_extent": "40e-9",
                    "corner_transition_distance": "airbox_boundary",
                },
            },
            airbox_bounds=((-10.0, -8.0, -2.0), (10.0, 8.0, 2.0)),
            component_aware=True,
        )

        kinds = [field["kind"] for field in fields]
        self.assertNotIn("ComponentRestrictedRectangularPerimeter", kinds)
        self.assertEqual(kinds, ["EdgeDistanceThreshold", "CornerDistanceThreshold"])

    def test_box_edge_corner_refinement_emits_air_side_distance_fields(self) -> None:
        left = fm.Box(10.0, 4.0, 1.0, name="left")
        fields = _build_perimeter_refinement_fields(
            [left],
            default_hmax=500e-9,
            override_by_name={
                "left": {
                    "edge_hmax": "5e-9",
                    "edge_thickness": "1.0",
                    "edge_transition_distance": "60e-9",
                    "corner_hmax": "3e-9",
                    "corner_extent": "0.75",
                    "corner_transition_distance": "40e-9",
                    "transition_growth": 1.35,
                },
            },
            component_aware=True,
        )

        kinds = [field["kind"] for field in fields]
        self.assertIn("ComponentRestrictedBox", kinds)
        self.assertIn("EdgeDistanceThreshold", kinds)
        self.assertIn("CornerDistanceThreshold", kinds)
        edge_fields = [field for field in fields if field["kind"] == "EdgeDistanceThreshold"]
        corner_fields = [field for field in fields if field["kind"] == "CornerDistanceThreshold"]
        self.assertEqual(len(edge_fields), 1)
        self.assertEqual(len(corner_fields), 1)
        self.assertEqual(edge_fields[0]["params"]["Grading"], "geometric")
        self.assertAlmostEqual(edge_fields[0]["params"]["GrowthRate"], 1.35)
        self.assertAlmostEqual(edge_fields[0]["params"]["DistMin"], 1.0)
        self.assertAlmostEqual(edge_fields[0]["params"]["DistMax"], 1.0 + 60e-9)
        self.assertEqual(corner_fields[0]["params"]["Grading"], "geometric")
        self.assertAlmostEqual(corner_fields[0]["params"]["GrowthRate"], 1.35)
        self.assertAlmostEqual(corner_fields[0]["params"]["DistMin"], 0.75)
        self.assertAlmostEqual(corner_fields[0]["params"]["DistMax"], 0.75 + 40e-9)

    def test_perimeter_refinement_allows_interface_shell_coexistence(self) -> None:
        left = fm.Box(10.0, 4.0, 1.0, name="left")
        fields = _build_field_stack(
            [left],
            default_hmax=20e-9,
            per_geometry=[
                {
                    "geometry": "left",
                    "bulk_hmax": "10e-9",
                    "interface_hmax": "3e-9",
                    "interface_thickness": "8e-9",
                    "edge_hmax": "5e-9",
                    "edge_thickness": "1.0",
                },
            ],
            component_aware=True,
        )
        kinds = [field["kind"] for field in fields]
        self.assertIn("InterfaceShellThreshold", kinds)
        self.assertIn("ComponentRestrictedBox", kinds)

    def test_perimeter_refinement_uses_edge_threshold_for_non_box_geometry(self) -> None:
        left = fm.Cylinder(2.0, 1.0, name="left")
        fields = _build_perimeter_refinement_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={
                "left": {
                    "edge_hmax": "5e-9",
                    "edge_thickness": "1.0",
                },
            },
            component_aware=True,
        )
        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "EdgeDistanceThreshold")
        self.assertEqual(fields[0]["params"]["Selector"], {"mode": "all_boundary_curves"})
        self.assertAlmostEqual(fields[0]["params"]["SizeMin"], 5e-9)

    def test_perimeter_refinement_uses_explicit_corner_threshold_for_non_box_geometry(self) -> None:
        left = fm.Cylinder(2.0, 1.0, name="left")
        fields = _build_perimeter_refinement_fields(
            [left],
            default_hmax=20e-9,
            override_by_name={
                "left": {
                    "edge_hmax": "5e-9",
                    "edge_thickness": "1.0",
                    "corner_hmax": "3e-9",
                    "corner_extent": "0.25",
                },
            },
            component_aware=True,
        )
        self.assertEqual(len(fields), 2)
        self.assertEqual(fields[0]["kind"], "EdgeDistanceThreshold")
        self.assertAlmostEqual(fields[0]["params"]["SizeMin"], 5e-9)
        self.assertEqual(fields[1]["kind"], "CornerDistanceThreshold")
        self.assertEqual(fields[1]["params"]["Selector"], {"mode": "all_boundary_curve_endpoints"})
        self.assertAlmostEqual(fields[1]["params"]["SizeMin"], 3e-9)
        self.assertAlmostEqual(fields[1]["params"]["DistMin"], 0.0)
        self.assertAlmostEqual(fields[1]["params"]["DistMax"], 0.25)
        self.assertEqual(fields[1]["params"]["Source"], "per_geometry.corner_maximum_element_size")
        self.assertEqual(fields[1]["params"]["Grading"], "geometric")

    def test_flat_arch_waveguide_air_shell_uses_analytic_box_distance(self) -> None:
        geometry = fm.ArchWaveguide(
            length=10.0,
            width=4.0,
            height=1.0,
            arch_height=0.0,
            name="flat_arch",
        )
        fields = _build_field_stack(
            [geometry],
            default_hmax=20.0,
            per_geometry=[
                {
                    "geometry": "flat_arch",
                    "hmax": 10.0,
                    "interface_hmax": 2.0,
                    "interface_thickness": 1.0,
                    "transition_distance": 5.0,
                    "transition_growth": 1.45,
                },
            ],
            component_aware=True,
        )

        analytic_fields = [
            field for field in fields if field["kind"] == "AxisAlignedBoxDistanceThreshold"
        ]
        self.assertEqual(len(analytic_fields), 2)
        self.assertEqual(analytic_fields[0]["params"]["BoundsMin"], [-5.0, -2.0, -0.5])
        self.assertEqual(analytic_fields[0]["params"]["BoundsMax"], [5.0, 2.0, 0.5])
        self.assertEqual(analytic_fields[0]["params"]["Source"], "interface_hmax")
        self.assertEqual(analytic_fields[1]["params"]["Source"], "transition_distance")
        self.assertEqual(analytic_fields[1]["params"]["Grading"], "geometric")
        self.assertEqual(analytic_fields[1]["params"]["GrowthRate"], 1.45)

    def test_airbox_boundary_transition_token_resolves_from_object_and_airbox_bounds(self) -> None:
        geometry = fm.ArchWaveguide(
            length=2500e-9,
            width=1000e-9,
            height=40e-9,
            arch_height=0.0,
            name="flat_arch",
        )
        fields = _build_field_stack(
            [geometry],
            default_hmax=500e-9,
            per_geometry=[
                {
                    "geometry": "flat_arch",
                    "hmax": 40e-9,
                    "interface_hmax": 40e-9,
                    "interface_thickness": 40e-9,
                    "transition_distance": "airbox_boundary",
                    "edge_hmax": 40e-9,
                    "edge_thickness": 40e-9,
                    "edge_transition_distance": "airbox_boundary",
                    "corner_hmax": 40e-9,
                    "corner_extent": 40e-9,
                    "corner_transition_distance": "airbox_boundary",
                },
            ],
            airbox_bounds=(
                (-2000e-9, -1250e-9, -300e-9),
                (2000e-9, 1250e-9, 300e-9),
            ),
            component_aware=True,
        )

        transition_fields = [
            field
            for field in fields
            if field["kind"] == "AxisAlignedBoxDistanceThreshold"
            and field["params"].get("Source") == "airbox_boundary"
        ]
        edge_fields = [field for field in fields if field["kind"] == "EdgeDistanceThreshold"]
        corner_fields = [field for field in fields if field["kind"] == "CornerDistanceThreshold"]

        self.assertEqual(len(transition_fields), 1)
        self.assertEqual(len(edge_fields), 1)
        self.assertEqual(len(corner_fields), 1)
        self.assertAlmostEqual(transition_fields[0]["params"]["DistMin"], 40e-9)
        self.assertAlmostEqual(transition_fields[0]["params"]["DistMax"], 750e-9)
        self.assertEqual(
            transition_fields[0]["params"]["AirboxBoundsMin"],
            [-2000e-9, -1250e-9, -300e-9],
        )
        self.assertEqual(
            transition_fields[0]["params"]["AirboxBoundsMax"],
            [2000e-9, 1250e-9, 300e-9],
        )
        self.assertAlmostEqual(edge_fields[0]["params"]["DistMin"], 40e-9)
        self.assertAlmostEqual(edge_fields[0]["params"]["DistMax"], 750e-9)
        expected_corner_distance = ((750e-9) ** 2 + (750e-9) ** 2 + (280e-9) ** 2) ** 0.5
        self.assertAlmostEqual(corner_fields[0]["params"]["DistMin"], 40e-9)
        self.assertAlmostEqual(
            corner_fields[0]["params"]["DistMax"],
            expected_corner_distance,
        )

    def test_airbox_boundary_transition_token_requires_airbox_bounds(self) -> None:
        geometry = fm.ArchWaveguide(
            length=2500e-9,
            width=1000e-9,
            height=40e-9,
            arch_height=0.0,
            name="flat_arch",
        )

        with self.assertRaisesRegex(
            ValueError,
            "airbox_boundary transition distance requires rectangular airbox bounds",
        ):
            _build_field_stack(
                [geometry],
                default_hmax=500e-9,
                per_geometry=[
                    {
                        "geometry": "flat_arch",
                        "hmax": 40e-9,
                        "interface_hmax": 40e-9,
                        "interface_thickness": 40e-9,
                        "transition_distance": "airbox_boundary",
                    },
                ],
                component_aware=True,
            )

    def test_corner_threshold_does_not_inherit_surface_transition_distance(self) -> None:
        left = fm.Cylinder(2.0, 1.0, name="left")
        fields = _build_perimeter_refinement_fields(
            [left],
            default_hmax=500e-9,
            override_by_name={
                "left": {
                    "corner_hmax": "2e-9",
                    "corner_extent": "2e-9",
                    "transition_distance": "220e-9",
                },
            },
            component_aware=True,
        )

        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "CornerDistanceThreshold")
        self.assertAlmostEqual(fields[0]["params"]["SizeMin"], 2e-9)
        self.assertAlmostEqual(fields[0]["params"]["SizeMax"], 500e-9)
        self.assertAlmostEqual(fields[0]["params"]["DistMin"], 0.0)
        self.assertAlmostEqual(fields[0]["params"]["DistMax"], 2e-9)

    def test_corner_threshold_uses_explicit_corner_transition_distance(self) -> None:
        left = fm.Cylinder(2.0, 1.0, name="left")
        fields = _build_perimeter_refinement_fields(
            [left],
            default_hmax=500e-9,
            override_by_name={
                "left": {
                    "corner_hmax": "2e-9",
                    "corner_extent": "2e-9",
                    "corner_transition_distance": "60e-9",
                    "transition_distance": "220e-9",
                },
            },
            component_aware=True,
        )

        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "CornerDistanceThreshold")
        self.assertAlmostEqual(fields[0]["params"]["DistMin"], 2e-9)
        self.assertAlmostEqual(fields[0]["params"]["DistMax"], 62e-9)

    def test_edge_threshold_does_not_inherit_surface_transition_distance(self) -> None:
        left = fm.Cylinder(2.0, 1.0, name="left")
        fields = _build_perimeter_refinement_fields(
            [left],
            default_hmax=500e-9,
            override_by_name={
                "left": {
                    "edge_hmax": "2e-9",
                    "edge_thickness": "2e-9",
                    "transition_distance": "220e-9",
                },
            },
            component_aware=True,
        )
        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "EdgeDistanceThreshold")
        self.assertAlmostEqual(fields[0]["params"]["SizeMin"], 2e-9)
        self.assertAlmostEqual(fields[0]["params"]["SizeMax"], 500e-9)
        self.assertAlmostEqual(fields[0]["params"]["DistMin"], 0.0)
        self.assertAlmostEqual(fields[0]["params"]["DistMax"], 2e-9)

    def test_edge_threshold_uses_explicit_edge_transition_distance(self) -> None:
        left = fm.Cylinder(2.0, 1.0, name="left")
        fields = _build_perimeter_refinement_fields(
            [left],
            default_hmax=500e-9,
            override_by_name={
                "left": {
                    "edge_hmax": "2e-9",
                    "edge_thickness": "2e-9",
                    "edge_transition_distance": "180e-9",
                    "transition_distance": "80e-9",
                },
            },
            component_aware=True,
        )
        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "EdgeDistanceThreshold")
        self.assertAlmostEqual(fields[0]["params"]["DistMin"], 2e-9)
        self.assertAlmostEqual(fields[0]["params"]["DistMax"], 182e-9)

    def test_edge_threshold_uses_geometric_grading_and_growth_rate(self) -> None:
        left = fm.Cylinder(2.0, 1.0, name="left")
        fields = _build_perimeter_refinement_fields(
            [left],
            default_hmax=500e-9,
            override_by_name={
                "left": {
                    "edge_hmax": "2e-9",
                    "edge_thickness": "2e-9",
                    "edge_transition_distance": "80e-9",
                    "transition_growth": 1.35,
                },
            },
            component_aware=True,
        )

        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "EdgeDistanceThreshold")
        self.assertEqual(fields[0]["params"]["Grading"], "geometric")
        self.assertAlmostEqual(fields[0]["params"]["GrowthRate"], 1.35)

    def test_corner_threshold_uses_transition_growth_rate(self) -> None:
        left = fm.Cylinder(2.0, 1.0, name="left")
        fields = _build_perimeter_refinement_fields(
            [left],
            default_hmax=500e-9,
            override_by_name={
                "left": {
                    "corner_hmax": "2e-9",
                    "corner_extent": "2e-9",
                    "corner_transition_distance": "40e-9",
                    "transition_growth": 1.4,
                },
            },
            component_aware=True,
        )

        self.assertEqual(len(fields), 1)
        self.assertEqual(fields[0]["kind"], "CornerDistanceThreshold")
        self.assertEqual(fields[0]["params"]["Grading"], "geometric")
        self.assertAlmostEqual(fields[0]["params"]["GrowthRate"], 1.4)

    def test_mesh_options_from_runtime_metadata_parses_boundary_layer_targets(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        options = _mesh_options_from_runtime_metadata(
            {
                "per_geometry": [
                    {
                        "geometry": "left",
                        "boundary_layer_count": 3,
                        "boundary_layer_thickness": "1e-9",
                        "boundary_layer_stretching": 1.25,
                        "boundary_layer_target_surface_tags": [11, 12],
                        "boundary_layer_target_curve_tags": [21],
                    }
                ]
            },
            geometries=[left],
            default_hmax=20e-9,
            component_aware=True,
        )
        self.assertEqual(options.boundary_layer_count, 3)
        self.assertAlmostEqual(options.boundary_layer_thickness, 1e-9)
        self.assertAlmostEqual(options.boundary_layer_stretching, 1.25)
        self.assertEqual(options.boundary_layer_target_surface_tags, [11, 12])
        self.assertEqual(options.boundary_layer_target_curve_tags, [21])

    def test_mesh_options_from_runtime_metadata_parses_boundary_layer_selectors(self) -> None:
        selector = {
            "kind": "nearest_surface_to_point",
            "geometry": "left",
            "point": [50e-9, 0.0, 2.5e-9],
            "count": 1,
        }
        options = _mesh_options_from_runtime_metadata(
            {
                "mesh_options": {
                    "boundary_layer_count": 3,
                    "boundary_layer_thickness": "1e-9",
                    "boundary_layer_target_surface_selectors": [selector],
                }
            },
            geometries=[fm.Box(100e-9, 20e-9, 5e-9, name="left")],
            default_hmax=20e-9,
        )

        self.assertEqual(options.boundary_layer_count, 3)
        self.assertEqual(options.boundary_layer_target_surface_selectors, [selector])

    def test_mesh_options_from_runtime_metadata_merges_multi_object_boundary_layer_selectors(self) -> None:
        left_selector = fm.mesh.nearest_surface_to_point(
            point=(-1.0, 0.0, 0.0),
            geometry="left",
        )
        right_selector = fm.mesh.nearest_curve_to_point(
            point=(1.0, 0.0, 0.0),
            geometry="right",
        )

        options = _mesh_options_from_runtime_metadata(
            {
                "per_geometry": [
                    {
                        "geometry": "left",
                        "boundary_layer_count": 3,
                        "boundary_layer_thickness": "1e-9",
                        "boundary_layer_target_surface_selectors": [left_selector],
                    },
                    {
                        "geometry": "right",
                        "boundary_layer_count": 3,
                        "boundary_layer_thickness": "1e-9",
                        "boundary_layer_target_curve_selectors": [right_selector],
                    },
                ]
            },
            geometries=[
                fm.Box(2.0, 2.0, 2.0, name="left"),
                fm.Box(2.0, 2.0, 2.0, name="right"),
            ],
            default_hmax=20e-9,
            component_aware=True,
        )

        self.assertEqual(options.boundary_layer_count, 3)
        self.assertAlmostEqual(options.boundary_layer_thickness, 1e-9)
        self.assertEqual(options.boundary_layer_target_surface_selectors, [left_selector])
        self.assertEqual(options.boundary_layer_target_curve_selectors, [right_selector])

    def test_gmsh_selector_resolver_uses_geometry_scoped_candidates(self) -> None:
        class FakeOcc:
            def __init__(self) -> None:
                self.calls: list[tuple[float, float, float, list[tuple[int, int]], int]] = []

            def getClosestEntities(
                self,
                x: float,
                y: float,
                z: float,
                dim_tags: list[tuple[int, int]],
                n: int = 1,
            ) -> tuple[list[tuple[int, int]], list[float], list[float]]:
                self.calls.append((x, y, z, dim_tags, n))
                return [(2, 7)], [2.5e-9], [x, y, z]

        class FakeModel:
            def __init__(self) -> None:
                self.occ = FakeOcc()

            def getEntities(self, dim: int) -> list[tuple[int, int]]:
                return [(dim, 7), (dim, 8)]

        fake_gmsh = SimpleNamespace(model=FakeModel())
        selectors = [
            {
                "kind": "nearest_surface_to_point",
                "geometry": "left",
                "point": [50e-9, 0.0, 2.5e-9],
                "count": 1,
            }
        ]

        tags, reports = resolve_entity_selectors(
            fake_gmsh,
            selectors,
            dimension=2,
            component_surface_tags={"left": [7]},
        )

        self.assertEqual(tags, [7])
        self.assertEqual(fake_gmsh.model.occ.calls[0][3], [(2, 7)])
        self.assertEqual(reports[0]["selector"], selectors[0])
        self.assertEqual(reports[0]["resolved_tags"], [7])
        self.assertEqual(reports[0]["distances"], [2.5e-9])

    def test_gmsh_orphan_diagnostics_report_orphan_entities(self) -> None:
        class FakeModel:
            def getEntities(self, dim: int) -> list[tuple[int, int]]:
                if dim == 2:
                    return [(2, 3), (2, 4)]
                return []

            def isEntityOrphan(self, dim: int, tag: int) -> bool:
                return dim == 2 and tag == 4

        diagnostics = collect_orphan_entity_diagnostics(
            SimpleNamespace(model=FakeModel())
        )

        self.assertEqual(diagnostics, [{"dimension": 2, "tag": 4}])

    def test_apply_mesh_options_resolves_boundary_layer_surface_selectors(self) -> None:
        try:
            import gmsh
        except ImportError as exc:
            self.skipTest(f"gmsh not available: {exc}")

        gmsh.initialize()
        try:
            gmsh.model.add("boundary_layer_selector")
            gmsh.model.occ.addBox(0.0, 0.0, 0.0, 100.0, 20.0, 5.0)
            gmsh.model.occ.synchronize()

            report = _apply_mesh_options(
                gmsh,
                hmax=20.0,
                order=1,
                opts=MeshOptions(
                    boundary_layer_count=1,
                    boundary_layer_thickness=1.0,
                    boundary_layer_target_surface_selectors=[
                        fm.mesh.nearest_surface_to_point(
                            point=(50.0, 10.0, 5.0),
                        )
                    ],
                    compute_quality=False,
                    per_element_quality=False,
                ),
            )

            self.assertEqual(len(report.selector_resolution), 1)
            resolved_tags = report.selector_resolution[0]["resolved_tags"]
            self.assertEqual(len(resolved_tags), 1)
            self.assertIn((2, resolved_tags[0]), gmsh.model.getEntities(2))
        finally:
            gmsh.finalize()

    def test_public_boundary_layers_helper_requires_explicit_targets(self) -> None:
        with self.assertRaisesRegex(ValueError, "target_surface_tags or target_curve_tags"):
            fm.mesh.boundary_layers(count=3, first_layer_thickness=1e-9)

    def test_field_stack_combines_all_layers(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        right = fm.Box(3.0, 2.0, 2.0, name="right")
        fields = _build_field_stack(
            [left, right],
            default_hmax=20e-9,
            per_geometry=[
                {
                    "geometry": "left",
                    "bulk_hmax": "8e-9",
                    "interface_hmax": "4e-9",
                    "interface_thickness": "12e-9",
                    "transition_distance": "24e-9",
                },
                {"geometry": "right", "bulk_hmax": "6e-9", "interface_hmax": "3e-9"},
            ],
        )
        kinds = [f["kind"] for f in fields]
        # Both objects contribute bulk + interface; only the explicit
        # transition_distance contributes a transition shell.
        self.assertIn("Box", kinds)
        self.assertIn("BoundsSurfaceThreshold", kinds)
        # Expect 2 bulk, 2 interface, 1 transition.
        self.assertGreaterEqual(len(fields), 5)

    def test_field_stack_component_aware_kinds(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_field_stack(
            [left],
            default_hmax=20e-9,
            per_geometry=[
                {
                    "geometry": "left",
                    "bulk_hmax": "8e-9",
                    "interface_hmax": "4e-9",
                    "transition_distance": "30e-9",
                },
            ],
            component_aware=True,
        )
        kinds = [f["kind"] for f in fields]
        self.assertIn("ComponentVolumeConstant", kinds)
        self.assertIn("InterfaceShellThreshold", kinds)
        self.assertIn("TransitionShellThreshold", kinds)

    def test_field_stack_no_fields_when_coarser_than_default(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        fields = _build_field_stack(
            [left],
            default_hmax=5e-9,
            per_geometry=[{"geometry": "left", "bulk_hmax": "10e-9"}],
        )
        self.assertEqual(len(fields), 0)

    def test_two_objects_different_bulk_hmax_produce_distinct_fields(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        right = fm.Box(3.0, 2.0, 2.0, name="right")
        fields = _build_object_bulk_fields(
            [left, right],
            default_hmax=20e-9,
            override_by_name={
                "left": {"bulk_hmax": "5e-9"},
                "right": {"bulk_hmax": "10e-9"},
            },
        )
        self.assertEqual(len(fields), 2)
        vin_values = {f["params"]["VIn"] for f in fields}
        self.assertIn(5e-9, vin_values)
        self.assertIn(10e-9, vin_values)

    def test_fallback_box_path_diagnostic_on_stderr(self) -> None:
        """Verify that when Box fields are used, the field stack reports them."""
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            with patch.dict(os.environ, {"FULLMAG_PROGRESS": "1"}, clear=False):
                fields = _build_field_stack(
                    [left],
                    default_hmax=20e-9,
                    per_geometry=[{"geometry": "left", "bulk_hmax": "8e-9"}],
                )
        output = stderr.getvalue()
        self.assertGreater(len(fields), 0)
        self.assertIn("Field stack:", output)
        self.assertIn("bulk=", output)

    # ------------------------------------------------------------------
    # Regression tests for A1–A3, B2 audit findings (2026-04-08)
    # ------------------------------------------------------------------

    def test_resolve_object_preview_target_recipe_beats_workflow(self) -> None:
        """Recipe hmax must override workflow per_geometry hmax (A1)."""
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        hints = fm.FEM(order=1, hmax=100e-9)
        target = resolve_object_preview_target(
            left,
            hints,
            mesh_workflow={
                "per_geometry": [{"geometry": "left", "hmax": "50e-9"}],
            },
            per_object_recipes={
                "left": PerObjectMeshRecipe(hmax=20e-9),
            },
        )
        self.assertAlmostEqual(target.hmax, 20e-9)
        self.assertEqual(target.source, "recipe_override")

    def test_recipe_hmax_and_hmin_share_trimmed_exact_owner_precedence(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        recipes = {
            "left_geom": PerObjectMeshRecipe(hmax=5e-9, hmin=2e-9),
            " left ": PerObjectMeshRecipe(hmax=20e-9, hmin=10e-9),
        }
        target = resolve_object_preview_target(
            left,
            fm.FEM(order=1, hmax=100e-9),
            per_object_recipes=recipes,
            owner_geometry_names=("left",),
        )
        lower_bounds = _build_scoped_lower_bound_fields(
            [left],
            per_geometry=[],
            per_object_recipes=recipes,
            object_regions=[],
            owner_geometry_names=("left",),
        )

        self.assertEqual((target.hmax, target.source), (20e-9, "recipe_override"))
        self.assertEqual(
            [field["params"]["MinimumElementSize"] for field in lower_bounds],
            [10e-9],
        )

    def test_alias_colliding_geometry_hmax_targets_remain_bound_through_realization(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        left_geom = fm.Box(100e-9, 100e-9, 20e-9, name="left_geom")
        owner_names = (left.geometry_name, left_geom.geometry_name)
        hints = fm.FEM(order=1, hmax=100e-9)
        mesh_workflow = {
            "per_geometry": [
                {
                    "geometry": "left",
                    "hmax": 10e-9,
                    "surface_hmax": 4e-9,
                },
                {
                    "geometry": "left_geom",
                    "hmax": 20e-9,
                    "surface_hmax": 8e-9,
                },
            ]
        }
        recipes = {"left": PerObjectMeshRecipe(hmax=5e-9, hmin=2e-9)}

        left_target = resolve_object_preview_target(
            left,
            hints,
            mesh_workflow=mesh_workflow,
            per_object_recipes=recipes,
            owner_geometry_names=owner_names,
        )
        left_geom_target = resolve_object_preview_target(
            left_geom,
            hints,
            mesh_workflow=mesh_workflow,
            per_object_recipes=recipes,
            owner_geometry_names=owner_names,
        )
        self.assertEqual((left_target.hmax, left_target.source), (5e-9, "recipe_override"))
        self.assertEqual(
            (left_geom_target.hmax, left_geom_target.source),
            (20e-9, "workflow_override"),
        )

        shared = resolve_shared_domain_targets(
            [left, left_geom],
            hints,
            airbox_hmax=200e-9,
            mesh_workflow=mesh_workflow,
            per_object_recipes=recipes,
        )
        self.assertEqual(
            {name: target.hmax for name, target in shared.per_object.items()},
            {"left": 5e-9, "left_geom": 20e-9},
        )

        surface_kwargs = mesh_asset_pipeline._surface_trimesh_kwargs_for_geometry(
            left_geom,
            {},
            mesh_workflow,
            owner_geometry_names=owner_names,
        )
        self.assertEqual(surface_kwargs["surface_maximum_element_size"], 8e-9)

        component_fields = _build_field_stack(
            [left_geom, left],
            default_hmax=50e-9,
            per_geometry=[
                {
                    "geometry": left.geometry_name,
                    "bulk_hmax": 10e-9,
                    "interface_hmax": 4e-9,
                },
                {
                    "geometry": left_geom.geometry_name,
                    "bulk_hmax": 20e-9,
                    "interface_hmax": 8e-9,
                },
            ],
            owner_geometry_names=owner_names,
            per_object_recipes=recipes,
            component_aware=True,
        )
        left_bulk_fields = [
            field
            for field in component_fields
            if field.get("kind") == "ComponentVolumeConstant"
            and field.get("params", {}).get("GeometryName") == left.geometry_name
        ]
        left_geom_bulk_fields = [
            field
            for field in component_fields
            if field.get("kind") == "ComponentVolumeConstant"
            and field.get("params", {}).get("GeometryName") == left_geom.geometry_name
        ]
        self.assertEqual(left_bulk_fields, [])
        self.assertEqual(
            [field["params"]["VIn"] for field in left_geom_bulk_fields],
            [20e-9],
        )
        self.assertFalse(
            any(field.get("params", {}).get("SizeMin") == 4e-9 for field in component_fields)
        )
        self.assertTrue(
            any(field.get("params", {}).get("SizeMin") == 8e-9 for field in component_fields)
        )

        region_options = _mesh_options_from_runtime_metadata(
            {
                "mesh_options": {
                    "scene_problem_patch": {
                        "object_regions": [
                            {
                                "region_id": "left:core",
                                "owner_object": "left",
                                "enabled": True,
                                "shape": {
                                    "kind": "box",
                                    "size": [20e-9, 20e-9, 10e-9],
                                    "center": [0.0, 0.0, 0.0],
                                },
                                "mesh_policy": {
                                    "maximum_element_size": 2e-9,
                                    "order": 1,
                                },
                            }
                        ]
                    }
                }
            },
            geometries=[left_geom, left],
            default_hmax=50e-9,
            component_aware=True,
        )
        region_fields = [
            field
            for field in region_options.size_fields
            if field.get("params", {}).get("Source") == "region_mesh_policy"
        ]
        self.assertTrue(region_fields)
        self.assertEqual(
            {field["params"]["GeometryName"] for field in region_fields},
            {"left"},
        )

        geometry_object_ids = {
            "left": "object-left",
            "left_geom": "object-left-geom",
        }
        generated: list[tuple[str, str, float, list[dict[str, object]]]] = []

        def generate(_geometry, *, object_id, hmax, order, options):
            generated.append(
                (
                    object_id,
                    _geometry.geometry_name,
                    float(hmax),
                    list(options.lower_bound_fields),
                )
            )
            return SimpleNamespace(
                n_nodes=4,
                n_elements=1,
                n_boundary_faces=4,
                to_ir=lambda mesh_name: {"mesh_name": mesh_name},
            )

        with (
            patch.object(problem_model, "_fem_mesh_cache_dir", return_value=None),
            patch.object(mesh_asset_pipeline, "generate_mesh", side_effect=generate),
            patch.object(mesh_asset_pipeline, "build_surface_preview_payload", return_value=None),
            patch.object(
                mesh_asset_pipeline,
                "_drop_degenerate_tetrahedra",
                side_effect=lambda mesh, **_kwargs: mesh,
            ),
            patch.object(fullmag_core, "validate_mesh_ir", return_value=True),
        ):
            assets = build_geometry_assets_for_request(
                requested_backend=BackendTarget.FEM,
                geometries=[left, left_geom],
                discretization=fm.DiscretizationHints(fem=hints),
                mesh_workflow=mesh_workflow,
                per_object_recipes=recipes,
                geometry_object_ids=geometry_object_ids,
            )

        self.assertEqual(
            [(object_id, name, hmax) for object_id, name, hmax, _lower_bounds in generated],
            [
                ("object-left", "left", 5e-9),
                ("object-left-geom", "left_geom", 20e-9),
            ],
        )
        self.assertEqual(
            [field["params"]["MinimumElementSize"] for field in generated[0][3]],
            [2e-9],
        )
        self.assertEqual(generated[1][3], [])
        self.assertEqual(
            [entry["geometry_name"] for entry in assets["fem_mesh_assets"]],
            ["left", "left_geom"],
        )

    def test_coarser_recipe_hmax_replaces_workflow_fields_but_keeps_manual_and_region_scopes(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        left_geom = fm.Box(100e-9, 100e-9, 20e-9, name="left_geom")
        hints = fm.FEM(order=1, hmax=100e-9)
        manual_hotspot = {
            "kind": "Box",
            "params": {
                "VIn": 3e-9,
                "VOut": 1.0e22,
                "XMin": -10e-9,
                "XMax": 10e-9,
                "YMin": -10e-9,
                "YMax": 10e-9,
                "ZMin": -5e-9,
                "ZMax": 5e-9,
                "Source": "manual_hotspot",
            },
        }
        object_regions = [
            {
                "region_id": "left:core",
                "owner_object": "left",
                "owner_geometry_name": "left",
                "enabled": True,
                "frame": "object",
                "shape": {
                    "kind": "box",
                    "size": [20e-9, 20e-9, 10e-9],
                    "center": [0.0, 0.0, 0.0],
                },
                "mesh_policy": {
                    "maximum_element_size": 2e-9,
                    "minimum_element_size": 1e-9,
                    "order": 1,
                },
            }
        ]
        mesh_workflow = {
            "per_geometry": [
                {
                    "geometry": "left",
                    "hmax": 10e-9,
                    "interface_hmax": 6e-9,
                    "size_fields": [manual_hotspot],
                },
                {
                    "geometry": "left_geom",
                    "hmax": 25e-9,
                    "interface_hmax": 5e-9,
                },
            ],
            "mesh_options": {
                "scene_problem_patch": {"object_regions": object_regions}
            },
        }
        recipes = {"left": PerObjectMeshRecipe(hmax=20e-9, hmin=2e-9)}
        geometry_object_ids = {
            "left": "object-left",
            "left_geom": "object-left-geom",
        }
        generated: dict[
            str,
            tuple[str, float, list[dict[str, object]], list[dict[str, object]]],
        ] = {}

        def generate(_geometry, *, object_id, hmax, order, options):
            generated[_geometry.geometry_name] = (
                object_id,
                float(hmax),
                list(options.size_fields),
                list(options.lower_bound_fields),
            )
            return SimpleNamespace(
                n_nodes=4,
                n_elements=1,
                n_boundary_faces=4,
                to_ir=lambda mesh_name: {"mesh_name": mesh_name},
            )

        with (
            patch.object(problem_model, "_fem_mesh_cache_dir", return_value=None),
            patch.object(mesh_asset_pipeline, "generate_mesh", side_effect=generate),
            patch.object(mesh_asset_pipeline, "build_surface_preview_payload", return_value=None),
            patch.object(
                mesh_asset_pipeline,
                "_drop_degenerate_tetrahedra",
                side_effect=lambda mesh, **_kwargs: mesh,
            ),
            patch.object(fullmag_core, "validate_mesh_ir", return_value=True),
        ):
            build_geometry_assets_for_request(
                requested_backend=BackendTarget.FEM,
                geometries=[left, left_geom],
                discretization=fm.DiscretizationHints(fem=hints),
                mesh_workflow=mesh_workflow,
                per_object_recipes=recipes,
                geometry_object_ids=geometry_object_ids,
            )

        left_object_id, left_hmax, left_fields, left_lower_bounds = generated["left"]
        self.assertEqual(left_object_id, geometry_object_ids["left"])
        self.assertEqual(left_hmax, 20e-9)
        self.assertFalse(
            any(
                field.get("kind") == "Box"
                and field.get("params", {}).get("VIn") == 10e-9
                for field in left_fields
            )
        )
        self.assertFalse(
            any(
                field.get("params", {}).get("SizeMin") == 6e-9
                for field in left_fields
            )
        )
        self.assertTrue(
            any(
                field.get("params", {}).get("Source") == "manual_hotspot"
                for field in left_fields
            )
        )
        self.assertTrue(
            any(
                field.get("params", {}).get("Source") == "region_mesh_policy"
                for field in left_fields
            )
        )
        self.assertEqual(
            {
                field["params"]["MinimumElementSize"]
                for field in left_lower_bounds
                if field["kind"] == "ComponentVolumeLowerBound"
            },
            {2e-9},
        )
        self.assertIn(
            1e-9,
            {
                field["params"]["MinimumElementSize"]
                for field in left_lower_bounds
            },
        )

        right_object_id, right_hmax, right_fields, _right_lower_bounds = generated["left_geom"]
        self.assertEqual(right_object_id, geometry_object_ids["left_geom"])
        self.assertEqual(right_hmax, 25e-9)
        self.assertTrue(
            any(
                field.get("kind") == "BoundsSurfaceThreshold"
                and field.get("params", {}).get("SizeMin") == 5e-9
                for field in right_fields
            )
        )

    def test_resolve_shared_domain_targets_recipe_beats_workflow(self) -> None:
        """Shared-domain: recipe hmax must override workflow per_geometry hmax (A1)."""
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        hints = fm.FEM(order=1, hmax=100e-9)
        resolved = resolve_shared_domain_targets(
            [left],
            hints,
            airbox_hmax=200e-9,
            mesh_workflow={
                "per_geometry": [{"geometry": "left", "hmax": "50e-9"}],
            },
            per_object_recipes={
                "left": PerObjectMeshRecipe(hmax=20e-9),
            },
        )
        self.assertAlmostEqual(resolved.per_object["left"].hmax, 20e-9, delta=1e-18)
        self.assertEqual(resolved.per_object["left"].source, "recipe_override")

    def test_resolve_shared_domain_targets_uses_canonical_recipe_maximum(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        resolved = resolve_shared_domain_targets(
            [left],
            fm.FEM(order=1, hmax=100e-9),
            airbox_hmax=200e-9,
            mesh_workflow={
                "per_geometry": [{"geometry": "left", "hmax": "50e-9"}],
            },
            per_object_recipes={
                "left": PerObjectMeshRecipe(maximum_element_size=20e-9),
            },
        )

        self.assertAlmostEqual(resolved.per_object["left"].hmax, 20e-9, delta=1e-18)
        self.assertEqual(resolved.per_object["left"].source, "recipe_override")

    def test_shared_target_source_tracks_the_field_that_supplies_hmax(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        resolved = resolve_shared_domain_targets(
            [left],
            fm.FEM(order=1, hmax=100e-9),
            airbox_hmax=None,
            mesh_workflow={
                "default_mesh": {"hmax": 80e-9},
                "per_geometry": [
                    {"geometry": "left", "mode": "custom", "hmax": 50e-9},
                ],
            },
            per_object_recipes={
                "left": PerObjectMeshRecipe(compute_quality=True),
            },
        )

        self.assertAlmostEqual(resolved.per_object["left"].hmax, 50e-9, delta=1e-18)
        self.assertEqual(resolved.per_object["left"].source, "local_override")

    def test_shared_domain_size_fields_keep_airbox_hmax_as_outer_target(self) -> None:
        """Airbox hmax must not replace FEM.hmax, but fields need it as VOut."""
        self.assertEqual(
            _shared_domain_size_field_default_hmax(
                fm.FEM(order=1, hmax=25e-9),
                AirboxOptions(maximum_element_size=80e-9),
            ),
            80e-9,
        )
        self.assertEqual(
            _shared_domain_size_field_default_hmax(
                fm.FEM(order=1, hmax=25e-9),
                None,
            ),
            25e-9,
        )

    def test_resolve_shared_domain_targets_effective_hmax_includes_per_object_coarser_override(self) -> None:
        """effective_hmax must include per-object hmax when it is coarser (A2)."""
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        hints = fm.FEM(order=1, hmax=100e-9)
        resolved = resolve_shared_domain_targets(
            [left],
            hints,
            airbox_hmax=None,
            mesh_workflow={
                "per_geometry": [{"geometry": "left", "hmax": "200e-9"}],
            },
            per_object_recipes=None,
        )
        # Per-object hmax (200 nm) is coarser than FEM.hmax (100 nm),
        # so effective_hmax must be at least 200 nm.
        self.assertGreaterEqual(resolved.effective_hmax, 200e-9)

    def test_recipe_hmax_filters_generated_workflow_fields_only(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="right").translate((250e-9, 0.0, 0.0))
        manual_left = {
            "kind": "ComponentVolumeConstant",
            "params": {
                "GeometryName": left.geometry_name,
                "VIn": 30e-9,
                "VOut": 1.0e22,
                "Source": "manual_owner_component",
            },
        }
        manual_right = {
            "kind": "ComponentVolumeConstant",
            "params": {
                "GeometryName": right.geometry_name,
                "VIn": 35e-9,
                "VOut": 1.0e22,
                "Source": "manual_foreign_component",
            },
        }
        per_geometry = [
            {
                "geometry": left.geometry_name,
                "bulk_hmax": 8e-9,
                "interface_hmax": 4e-9,
                "size_fields": [manual_left],
            },
            {
                "geometry": right.geometry_name,
                "bulk_hmax": 20e-9,
                "interface_hmax": 6e-9,
                "size_fields": [manual_right],
            },
        ]
        object_regions = [
            {
                "region_id": "left:core",
                "owner_object": left.geometry_name,
                "owner_geometry_name": left.geometry_name,
                "enabled": True,
                "shape": {
                    "kind": "box",
                    "size": [20e-9, 20e-9, 10e-9],
                    "center": [0.0, 0.0, 0.0],
                },
                "mesh_policy": {"maximum_element_size": 3e-9, "order": 1},
            }
        ]

        fields = _build_field_stack(
            [left, right],
            default_hmax=100e-9,
            per_geometry=per_geometry,
            owner_geometry_names=(left.geometry_name, right.geometry_name),
            per_object_recipes={left.geometry_name: PerObjectMeshRecipe(hmax=50e-9)},
            component_aware=True,
            object_regions=object_regions,
        )

        self.assertFalse(
            any(
                field.get("kind") == "ComponentVolumeConstant"
                and field.get("params", {}).get("GeometryName") == left.geometry_name
                and field.get("params", {}).get("VIn") == 8e-9
                and field.get("params", {}).get("Source") is None
                for field in fields
            )
        )
        self.assertFalse(
            any(field.get("params", {}).get("SizeMin") == 4e-9 for field in fields)
        )
        self.assertIn(manual_left, fields)
        self.assertTrue(
            any(
                field.get("kind") == "ComponentVolumeConstant"
                and field.get("params", {}).get("GeometryName") == right.geometry_name
                and field.get("params", {}).get("VIn") == 20e-9
                and field.get("params", {}).get("Source") is None
                for field in fields
            )
        )
        self.assertTrue(
            any(field.get("params", {}).get("SizeMin") == 6e-9 for field in fields)
        )
        self.assertIn(manual_right, fields)
        self.assertTrue(
            any(
                field.get("params", {}).get("Source") == "region_mesh_policy"
                and field.get("params", {}).get("GeometryName") == left.geometry_name
                for field in fields
            )
        )

    def test_shared_domain_recipe_hmax_preserves_manual_owner_fields_at_gmsh_boundary(self) -> None:
        from fullmag.meshing._gmsh_types import MeshData, MeshOptions, SharedDomainMeshResult

        left = fm.Box(size=(1.0, 1.0, 1.0), name="left")
        right = fm.Box(size=(1.0, 1.0, 1.0), name="right").translate((2.0, 0.0, 0.0))
        shared_domain_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [-0.5, -0.5, -0.5],
                    [0.5, -0.5, -0.5],
                    [-0.5, 0.5, -0.5],
                    [-0.5, -0.5, 0.5],
                    [1.5, -0.5, -0.5],
                    [2.5, -0.5, -0.5],
                    [1.5, 0.5, -0.5],
                    [1.5, -0.5, 0.5],
                    [-2.0, -2.0, -2.0],
                    [4.0, -2.0, -2.0],
                    [-2.0, 2.0, -2.0],
                    [-2.0, -2.0, 2.0],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray(
                [[0, 1, 2, 3], [4, 5, 6, 7], [8, 9, 10, 11]],
                dtype=np.int32,
            ),
            element_markers=np.asarray([1, 2, 3], dtype=np.int32),
            boundary_faces=np.empty((0, 3), dtype=np.int32),
            boundary_markers=np.empty((0,), dtype=np.int32),
        )
        fake_result = SharedDomainMeshResult(
            mesh=shared_domain_mesh,
            component_marker_tags={left.geometry_name: 1, right.geometry_name: 2},
            component_volume_tags={left.geometry_name: [11], right.geometry_name: [12]},
            component_surface_tags={left.geometry_name: [21], right.geometry_name: [22]},
            interface_surface_tags=[21, 22],
            outer_boundary_surface_tags=[31, 32, 33, 34, 35, 36],
        )
        manual_owner_component = {
            "kind": "ComponentVolumeConstant",
            "params": {
                "GeometryName": left.geometry_name,
                "VIn": 0.09,
                "VOut": 1.0e22,
                "Source": "manual_owner_component",
            },
        }
        manual_foreign_component = {
            "kind": "ComponentVolumeConstant",
            "params": {
                "GeometryName": right.geometry_name,
                "VIn": 0.11,
                "VOut": 1.0e22,
                "Source": "manual_foreign_component",
            },
        }
        object_core_relaxation = {
            "kind": "ObjectCoreRelaxation",
            "params": {
                "core_maximum_element_size": 0.08,
                "surface_maximum_element_size": 0.07,
                "surface_distance": 0.25,
                "edge_maximum_element_size": 0.06,
                "edge_distance": 0.2,
            },
        }
        object_regions = [
            {
                "region_id": "left:core",
                "owner_object": left.geometry_name,
                "owner_geometry_name": left.geometry_name,
                "enabled": True,
                "shape": {
                    "kind": "box",
                    "size": [0.2, 0.2, 0.2],
                    "center": [0.0, 0.0, 0.0],
                },
                "mesh_policy": {"maximum_element_size": 0.04, "order": 1},
            }
        ]
        mesh_workflow = {
            "per_geometry": [
                {
                    "geometry": left.geometry_name,
                    "bulk_hmax": 0.02,
                    "interface_hmax": 0.01,
                    "size_fields": [manual_owner_component, object_core_relaxation],
                },
                {
                    "geometry": right.geometry_name,
                    "bulk_hmax": 0.03,
                    "interface_hmax": 0.015,
                    "size_fields": [manual_foreign_component],
                },
            ]
        }
        captured_options: list[MeshOptions] = []

        def generate_via_occ(*_args: object, **kwargs: object) -> SharedDomainMeshResult:
            options = kwargs.get("options")
            self.assertIsInstance(options, MeshOptions)
            captured_options.append(options)
            return fake_result

        with patch(
            "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
            side_effect=generate_via_occ,
        ):
            mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[left, right],
                hints=fm.FEM(order=1, hmax=0.1),
                study_universe={
                    "mode": "manual",
                    "size": [8.0, 8.0, 8.0],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 0.2,
                },
                mesh_workflow=mesh_workflow,
                per_object_recipes={left.geometry_name: PerObjectMeshRecipe(hmax=0.05)},
                object_regions=object_regions,
            )

        self.assertEqual(len(captured_options), 1)
        self.assertEqual(report.build_mode, "conformal_occ")
        np.testing.assert_array_equal(
            mesh.element_markers,
            np.asarray([1, 2, 0], dtype=np.int32),
        )
        self.assertEqual(
            region_markers,
            [
                {"geometry_name": left.geometry_name, "marker": 1},
                {"geometry_name": right.geometry_name, "marker": 2},
            ],
        )

        fields = list(captured_options[0].size_fields)
        left_fields = [
            field
            for field in fields
            if field.get("params", {}).get("GeometryName") == left.geometry_name
        ]
        right_fields = [
            field
            for field in fields
            if field.get("params", {}).get("GeometryName") == right.geometry_name
        ]
        self.assertTrue(
            any(
                field.get("kind") == "ComponentVolumeConstant"
                and field.get("params", {}).get("VIn") == 0.05
                and field.get("params", {}).get("Source") is None
                for field in left_fields
            ),
            "the recipe-owned bulk field must reach the shared Gmsh generator",
        )
        self.assertFalse(
            any(
                field.get("kind") == "ComponentVolumeConstant"
                and field.get("params", {}).get("VIn") == 0.02
                and field.get("params", {}).get("Source") is None
                for field in left_fields
            ),
            "the generated workflow bulk field must be suppressed for the recipe owner",
        )
        self.assertFalse(
            any(field.get("params", {}).get("SizeMin") == 0.01 for field in fields),
            "the generated workflow interface field must be suppressed for the recipe owner",
        )
        self.assertIn(manual_owner_component, fields)
        core_fields = [
            field
            for field in left_fields
            if field.get("params", {}).get("Source") == "ObjectCoreRelaxation"
        ]
        self.assertEqual(
            [field.get("kind") for field in core_fields],
            [
                "ComponentVolumeConstant",
                "SurfaceDistanceThreshold",
                "EdgeDistanceThreshold",
            ],
        )
        self.assertTrue(
            all(field.get("params", {}).get("GeometryName") == left.geometry_name for field in core_fields)
        )
        region_fields = [
            field
            for field in left_fields
            if field.get("params", {}).get("Source") == "region_mesh_policy"
        ]
        self.assertEqual(len(region_fields), 1)
        self.assertEqual(region_fields[0].get("params", {}).get("VIn"), 0.04)
        self.assertTrue(
            any(
                field.get("kind") == "ComponentVolumeConstant"
                and field.get("params", {}).get("VIn") == 0.03
                and field.get("params", {}).get("Source") is None
                for field in right_fields
            ),
            "the foreign owner's generated workflow bulk field must remain unchanged",
        )
        self.assertTrue(
            any(field.get("params", {}).get("SizeMin") == 0.015 for field in fields),
            "the foreign owner's generated workflow interface field must remain unchanged",
        )
        self.assertIn(manual_foreign_component, fields)

    def test_per_object_recipe_hmax_does_not_auto_add_transition_shell(self) -> None:
        layer = fm.Box(size=(2000e-9, 600e-9, 10e-9), name="permalloy_layer")
        ring = fm.Difference(
            base=fm.Cylinder(radius=150e-9, height=50e-9, axis=(1.0, 0.0, 0.0), name="ring_outer"),
            tool=fm.Cylinder(radius=50e-9, height=50e-9, axis=(1.0, 0.0, 0.0), name="ring_inner"),
            name="cofeb_ring",
        )

        fields = _resolve_per_object_mesh_options(
            [layer, ring],
            {
                "permalloy_layer": PerObjectMeshRecipe(maximum_element_size=8e-9),
                "cofeb_ring": PerObjectMeshRecipe(maximum_element_size=25e-9),
            },
            SharedMeshAssemblyPolicy(),
            default_hmax=500e-9,
            bounds_by_name={
                "permalloy_layer": ((-1000e-9, -300e-9, -5e-9), (1000e-9, 300e-9, 5e-9)),
                "cofeb_ring": ((-25e-9, -150e-9, 15e-9), (25e-9, 150e-9, 315e-9)),
            },
            component_aware=True,
        )

        kinds = [field["kind"] for field in fields]
        self.assertEqual(kinds, ["ComponentVolumeConstant", "ComponentVolumeConstant"])
        self.assertNotIn("TransitionShellThreshold", kinds)

    def test_build_report_marks_degraded_when_component_aware_fails(self) -> None:
        """Build report degraded flag must be True when fallback was triggered (B2)."""
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        report = SharedDomainBuildReport(
            build_mode="concatenated_stl_fallback",
            fallbacks_triggered=["component_aware_import_failed"],
            effective_airbox_target=ResolvedAirboxTarget(hmax=100e-9),
            effective_per_object_targets={
                "left": ResolvedSharedObjectTarget(
                    geometry_name="left", hmax=20e-9, source="recipe_override",
                ),
            },
            used_size_field_kinds=["Box"],
            degraded=True,
        )
        self.assertTrue(report.degraded)
        self.assertIn("degraded", report.to_dict())
        self.assertTrue(report.to_dict()["degraded"])

    def test_build_report_keeps_occ_algorithm_retry_non_degraded(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        report = _build_shared_domain_build_report(
            [left],
            fm.FEM(order=1, hmax=20e-9),
            airbox=AirboxOptions(maximum_element_size=100e-9),
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "left", "marker": 1}],
            build_mode="conformal_occ",
            fallbacks_triggered=["conformal_occ_delaunay_degenerate_retry_frontal"],
            mesh_options=MeshOptions(algorithm_3d=ALGO_3D_FRONTAL),
        )

        self.assertFalse(report.degraded)
        self.assertEqual(
            report.fallbacks_triggered,
            ["conformal_occ_delaunay_degenerate_retry_frontal"],
        )

    def test_build_report_keeps_local_tet_optimization_non_degraded(self) -> None:
        left = fm.Box(2.0, 2.0, 2.0, name="left")
        report = _build_shared_domain_build_report(
            [left],
            fm.FEM(order=1, hmax=20e-9),
            airbox=AirboxOptions(maximum_element_size=100e-9),
            mesh_workflow=None,
            per_object_recipes=None,
            size_fields=[],
            region_markers=[{"geometry_name": "left", "marker": 1}],
            build_mode="conformal_occ",
            fallbacks_triggered=["conformal_occ_local_tet_optimization"],
            mesh_options=MeshOptions(algorithm_3d=ALGO_3D_DELAUNAY),
        )

        self.assertFalse(report.degraded)
        self.assertEqual(
            report.fallbacks_triggered,
            ["conformal_occ_local_tet_optimization"],
        )

    def test_conformal_occ_hxt_degenerate_retries_delaunay(self) -> None:
        left = fm.Box((20e-9, 20e-9, 10e-9), name="left")
        calls: list[int] = []

        def _mesh(degenerate: bool) -> MeshData:
            if degenerate:
                nodes = np.asarray(
                    [
                        [0.0, 0.0, 0.0],
                        [1e-8, 0.0, 0.0],
                        [0.0, 1e-8, 0.0],
                        [0.0, 0.0, 1e-50],
                    ],
                    dtype=np.float64,
                )
                elements = np.asarray([[0, 1, 2, 3]], dtype=np.int32)
                markers = np.asarray([0], dtype=np.int32)
            else:
                nodes = np.asarray(
                    [
                        [0.0, 0.0, 0.0],
                        [1e-8, 0.0, 0.0],
                        [0.0, 1e-8, 0.0],
                        [0.0, 0.0, 1e-8],
                        [2e-8, 0.0, 0.0],
                        [3e-8, 0.0, 0.0],
                        [2e-8, 1e-8, 0.0],
                        [2e-8, 0.0, 1e-8],
                    ],
                    dtype=np.float64,
                )
                elements = np.asarray([[0, 1, 2, 3], [4, 5, 6, 7]], dtype=np.int32)
                markers = np.asarray([0, 7], dtype=np.int32)
            return MeshData.from_legacy_tet4(
                nodes=nodes,
                elements=elements,
                element_markers=markers,
                boundary_faces=np.empty((0, 3), dtype=np.int32),
                boundary_markers=np.empty((0,), dtype=np.int32),
            )

        def _fake_occ(*args: object, **kwargs: object) -> SharedDomainMeshResult:
            options = kwargs.get("options")
            self.assertIsInstance(options, MeshOptions)
            calls.append(options.algorithm_3d)
            return SharedDomainMeshResult(
                mesh=_mesh(degenerate=len(calls) == 1),
                component_marker_tags={"left": 7},
                component_volume_tags={"left": [7]},
                component_surface_tags={"left": [1]},
                interface_surface_tags=[1],
                outer_boundary_surface_tags=[2],
            )

        with patch(
            "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
            side_effect=_fake_occ,
        ):
            mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[left],
                hints=fm.FEM(order=1, hmax=80e-9),
                study_universe={
                    "mode": "manual",
                    "size": [120e-9, 120e-9, 80e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 120e-9,
                    "airbox_hmin": 20e-9,
                },
                mesh_workflow={
                    "mesh_options": {"algorithm_3d": ALGO_3D_HXT},
                    "per_geometry": [
                        {
                            "geometry": "left",
                            "mode": "custom",
                            "hmax": 20e-9,
                        }
                    ],
                },
            )

        self.assertEqual(calls, [ALGO_3D_HXT, ALGO_3D_DELAUNAY])
        self.assertEqual(mesh.n_elements, 2)
        self.assertEqual(region_markers, [{"geometry_name": "left", "marker": 1}])
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)
        self.assertEqual(
            report.fallbacks_triggered,
            ["conformal_occ_hxt_degenerate_retry_delaunay"],
        )

    def test_conformal_occ_hxt_partial_degenerate_retries_delaunay_without_cleanup(self) -> None:
        left = fm.Box((20e-9, 20e-9, 10e-9), name="left")
        calls: list[int] = []

        def _mesh(partial_degenerate: bool) -> MeshData:
            return MeshData.from_legacy_tet4(
                nodes=np.asarray(
                    [
                        [0.0, 0.0, 0.0],
                        [1e-8, 0.0, 0.0],
                        [0.0, 1e-8, 0.0],
                        [0.0, 0.0, 1e-8],
                        [2e-8, 0.0, 0.0],
                        [3e-8, 0.0, 0.0],
                        [2e-8, 1e-8, 0.0],
                        (
                            [3e-8, 1e-8, 0.0]
                            if partial_degenerate
                            else [2e-8, 0.0, 1e-8]
                        ),
                    ],
                    dtype=np.float64,
                ),
                elements=np.asarray([[0, 1, 2, 3], [4, 5, 6, 7]], dtype=np.int32),
                element_markers=np.asarray([7, 7], dtype=np.int32),
                boundary_faces=np.empty((0, 3), dtype=np.int32),
                boundary_markers=np.empty((0,), dtype=np.int32),
            )

        def _fake_occ(*args: object, **kwargs: object) -> SharedDomainMeshResult:
            options = kwargs.get("options")
            self.assertIsInstance(options, MeshOptions)
            calls.append(options.algorithm_3d)
            return SharedDomainMeshResult(
                mesh=_mesh(partial_degenerate=len(calls) == 1),
                component_marker_tags={"left": 7},
                component_volume_tags={"left": [7]},
                component_surface_tags={"left": [1]},
                interface_surface_tags=[1],
                outer_boundary_surface_tags=[2],
            )

        with patch(
            "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
            side_effect=_fake_occ,
        ):
            cleaned_mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[left],
                hints=fm.FEM(order=1, hmax=80e-9),
                study_universe={
                    "mode": "manual",
                    "size": [120e-9, 120e-9, 80e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 120e-9,
                    "airbox_hmin": 20e-9,
                },
                mesh_workflow={
                    "mesh_options": {"algorithm_3d": ALGO_3D_HXT},
                    "per_geometry": [
                        {
                            "geometry": "left",
                            "mode": "custom",
                            "hmax": 20e-9,
                        }
                    ],
                },
            )

        self.assertEqual(calls, [ALGO_3D_HXT, ALGO_3D_DELAUNAY])
        self.assertEqual(cleaned_mesh.n_elements, 2)
        self.assertEqual(region_markers, [{"geometry_name": "left", "marker": 1}])
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)
        self.assertEqual(
            report.fallbacks_triggered,
            ["conformal_occ_hxt_degenerate_retry_delaunay"],
        )

    def test_conformal_occ_delaunay_degenerate_with_size_fields_retries_hxt_first(self) -> None:
        left = fm.Box((20e-9, 20e-9, 10e-9), name="left")
        calls: list[int] = []

        def _mesh(degenerate: bool) -> MeshData:
            if degenerate:
                nodes = np.asarray(
                    [
                        [0.0, 0.0, 0.0],
                        [1e-8, 0.0, 0.0],
                        [0.0, 1e-8, 0.0],
                        [0.0, 0.0, 1e-50],
                    ],
                    dtype=np.float64,
                )
                elements = np.asarray([[0, 1, 2, 3]], dtype=np.int32)
                markers = np.asarray([0], dtype=np.int32)
            else:
                nodes = np.asarray(
                    [
                        [0.0, 0.0, 0.0],
                        [1e-8, 0.0, 0.0],
                        [0.0, 1e-8, 0.0],
                        [0.0, 0.0, 1e-8],
                        [2e-8, 0.0, 0.0],
                        [3e-8, 0.0, 0.0],
                        [2e-8, 1e-8, 0.0],
                        [2e-8, 0.0, 1e-8],
                    ],
                    dtype=np.float64,
                )
                elements = np.asarray([[0, 1, 2, 3], [4, 5, 6, 7]], dtype=np.int32)
                markers = np.asarray([0, 7], dtype=np.int32)
            return MeshData.from_legacy_tet4(
                nodes=nodes,
                elements=elements,
                element_markers=markers,
                boundary_faces=np.empty((0, 3), dtype=np.int32),
                boundary_markers=np.empty((0,), dtype=np.int32),
            )

        def _fake_occ(*args: object, **kwargs: object) -> SharedDomainMeshResult:
            options = kwargs.get("options")
            self.assertIsInstance(options, MeshOptions)
            calls.append(options.algorithm_3d)
            return SharedDomainMeshResult(
                mesh=_mesh(degenerate=len(calls) == 1),
                component_marker_tags={"left": 7},
                component_volume_tags={"left": [7]},
                component_surface_tags={"left": [1]},
                interface_surface_tags=[1],
                outer_boundary_surface_tags=[2],
            )

        with patch(
            "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
            side_effect=_fake_occ,
        ):
            mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[left],
                hints=fm.FEM(order=1, hmax=80e-9),
                study_universe={
                    "mode": "manual",
                    "size": [120e-9, 120e-9, 80e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 120e-9,
                    "airbox_hmin": 20e-9,
                },
                mesh_workflow={
                    "mesh_options": {"algorithm_3d": ALGO_3D_DELAUNAY},
                    "per_geometry": [
                        {
                            "geometry": "left",
                            "mode": "custom",
                            "hmax": 20e-9,
                        }
                    ],
                },
            )

        self.assertEqual(calls, [ALGO_3D_DELAUNAY, ALGO_3D_HXT])
        self.assertEqual(mesh.n_elements, 2)
        self.assertEqual(region_markers, [{"geometry_name": "left", "marker": 1}])
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)
        self.assertEqual(
            report.fallbacks_triggered,
            ["conformal_occ_delaunay_degenerate_retry_hxt"],
        )

    def test_conformal_occ_hxt_degenerate_retries_through_frontal(self) -> None:
        left = fm.Box((20e-9, 20e-9, 10e-9), name="left")
        calls: list[int] = []

        def _mesh(degenerate: bool) -> MeshData:
            if degenerate:
                nodes = np.asarray(
                    [
                        [0.0, 0.0, 0.0],
                        [1e-8, 0.0, 0.0],
                        [0.0, 1e-8, 0.0],
                        [0.0, 0.0, 1e-50],
                    ],
                    dtype=np.float64,
                )
                elements = np.asarray([[0, 1, 2, 3]], dtype=np.int32)
                markers = np.asarray([0], dtype=np.int32)
            else:
                nodes = np.asarray(
                    [
                        [0.0, 0.0, 0.0],
                        [1e-8, 0.0, 0.0],
                        [0.0, 1e-8, 0.0],
                        [0.0, 0.0, 1e-8],
                        [2e-8, 0.0, 0.0],
                        [3e-8, 0.0, 0.0],
                        [2e-8, 1e-8, 0.0],
                        [2e-8, 0.0, 1e-8],
                    ],
                    dtype=np.float64,
                )
                elements = np.asarray([[0, 1, 2, 3], [4, 5, 6, 7]], dtype=np.int32)
                markers = np.asarray([0, 7], dtype=np.int32)
            return MeshData.from_legacy_tet4(
                nodes=nodes,
                elements=elements,
                element_markers=markers,
                boundary_faces=np.empty((0, 3), dtype=np.int32),
                boundary_markers=np.empty((0,), dtype=np.int32),
            )

        def _fake_occ(*args: object, **kwargs: object) -> SharedDomainMeshResult:
            options = kwargs.get("options")
            self.assertIsInstance(options, MeshOptions)
            calls.append(options.algorithm_3d)
            return SharedDomainMeshResult(
                mesh=_mesh(degenerate=len(calls) < 3),
                component_marker_tags={"left": 7},
                component_volume_tags={"left": [7]},
                component_surface_tags={"left": [1]},
                interface_surface_tags=[1],
                outer_boundary_surface_tags=[2],
            )

        with patch(
            "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
            side_effect=_fake_occ,
        ), patch(
            "fullmag.meshing.asset_pipeline.emit_progress"
        ) as emit_progress_mock, patch(
            "fullmag.meshing.asset_pipeline.emit_progress_event"
        ) as emit_progress_event_mock:
            mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[left],
                hints=fm.FEM(order=1, hmax=80e-9),
                study_universe={
                    "mode": "manual",
                    "size": [120e-9, 120e-9, 80e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 120e-9,
                    "airbox_hmin": 20e-9,
                },
                mesh_workflow={
                    "mesh_options": {"algorithm_3d": ALGO_3D_HXT},
                    "per_geometry": [
                        {
                            "geometry": "left",
                            "mode": "custom",
                            "hmax": 20e-9,
                        }
                    ],
                },
            )

        self.assertEqual(calls, [ALGO_3D_HXT, ALGO_3D_DELAUNAY, ALGO_3D_FRONTAL])
        self.assertEqual(mesh.n_elements, 2)
        self.assertEqual(region_markers, [{"geometry_name": "left", "marker": 1}])
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)
        self.assertEqual(
            report.fallbacks_triggered,
            [
                "conformal_occ_hxt_degenerate_retry_delaunay",
                "conformal_occ_delaunay_degenerate_retry_frontal",
            ],
        )
        progress_messages = [call.args[0] for call in emit_progress_mock.call_args_list]
        self.assertIn(
            "Conformal OCC mesh attempt 1 started with HXT (progress is indeterminate)",
            progress_messages,
        )
        self.assertTrue(
            any(
                "Conformal OCC mesh attempt 1 failed" in message
                and "starting attempt 2 with Delaunay" in message
                for message in progress_messages
            )
        )
        self.assertTrue(
            any(
                "Conformal OCC mesh attempt 2 failed" in message
                and "starting attempt 3 with Frontal" in message
                for message in progress_messages
            )
        )
        self.assertIn(
            "Conformal OCC mesh attempt 3 started with Frontal (progress is indeterminate)",
            progress_messages,
        )
        attempt_events = [
            call.args[0]
            for call in emit_progress_event_mock.call_args_list
            if call.args[0].get("attempt_index") is not None
        ]
        self.assertEqual(
            [
                (
                    event["attempt_index"],
                    event["algorithm_3d"],
                    event["attempt_status"],
                    event.get("progress_percent"),
                )
                for event in attempt_events
            ],
            [
                (1, "HXT", "active", None),
                (1, "HXT", "failed_recoverable", None),
                (2, "Delaunay", "active", None),
                (2, "Delaunay", "failed_recoverable", None),
                (3, "Frontal", "active", None),
                (3, "Frontal", "completed", None),
            ],
        )
        self.assertEqual(
            attempt_events[-2]["progress_label"],
            "Attempt 3 — Frontal — progress indeterminate",
        )
        recoverable_failures = [
            event
            for event in attempt_events
            if event["attempt_status"] == "failed_recoverable"
        ]
        self.assertTrue(
            all(
                "degenerate tetra volume" in event["attempt_failure_reason"]
                for event in recoverable_failures
            )
        )
        self.assertEqual(
            [event["next_algorithm_3d"] for event in recoverable_failures],
            ["Delaunay", "Frontal"],
        )

    def test_multi_object_sizing_cylinder_and_waveguide(self) -> None:
        """Verify that a multi-object shared-domain mesh generation with Cylinder,

        ArchWaveguide, and Airbox respects per-object hmax/hmin size fields.
        """
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        cylinder_base = fm.Cylinder(radius=100e-9, height=50e-9, name="cylinder_base")
        cylinder = fm.Translate(cylinder_base, (0.0, 300e-9, 0.0), name="cylinder")
        waveguide = fm.ArchWaveguide(
            length=800e-9,
            width=150e-9,
            height=30e-9,
            arch_height=40e-9,
            z0=-20e-9,
            name="waveguide",
        )

        per_object_recipes = {
            "cylinder": PerObjectMeshRecipe(hmax=10e-9, hmin=2e-9),
            "waveguide": PerObjectMeshRecipe(hmax=15e-9, hmin=3e-9),
        }

        study_universe = {
            "mode": "manual",
            "size": [1.5e-6, 1.2e-6, 400e-9],
            "center": [0.0, 100e-9, 0.0],
            "airbox_hmax": 120e-9,
            "airbox_hmin": 20e-9,
        }

        progress_messages: list[str] = []
        with patch(
            "fullmag.meshing.asset_pipeline.emit_progress",
            side_effect=progress_messages.append,
        ):
            mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[cylinder, waveguide],
                hints=fm.FEM(order=1, hmax=120e-9),
                study_universe=study_universe,
                per_object_recipes=per_object_recipes,
            )

        self.assertGreater(mesh.n_nodes, 0)
        self.assertGreater(mesh.n_elements, 0)
        self.assertEqual(len(region_markers), 2)
        self.assertEqual(
            report.build_mode,
            "conformal_occ",
            msg="\n".join(progress_messages),
        )
        self.assertFalse(report.degraded)
        self.assertTrue(
            set(report.fallbacks_triggered).issubset(
                {
                    "conformal_occ_hxt_degenerate_retry_delaunay",
                    "conformal_occ_hxt_degenerate_retry_frontal",
                    "conformal_occ_delaunay_degenerate_retry_hxt",
                    "conformal_occ_delaunay_degenerate_retry_frontal",
                    "shared_domain_degenerate_tetra_cleanup",
                }
            )
        )
        self.assertIn("ComponentVolumeConstant", report.used_size_field_kinds)

    def test_multi_object_box_and_cylinder_preserve_object_priority_under_coarse_airbox(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        cube = fm.Box((80e-9, 80e-9, 40e-9), name="cube")
        cylinder = fm.Translate(
            fm.Cylinder(radius=40e-9, height=40e-9, name="cylinder_base"),
            (150e-9, 0.0, 0.0),
            name="cylinder",
        )

        edge_pairs = np.asarray(
            [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
            dtype=np.int64,
        )

        def _region_edge_lengths(mesh: MeshData, marker: int) -> np.ndarray:
            elems = mesh.elements[np.asarray(mesh.element_markers) == marker]
            edges = elems[:, edge_pairs].reshape(-1, 2)
            edges.sort(axis=1)
            edges = np.unique(edges, axis=0)
            return np.linalg.norm(
                mesh.nodes[edges[:, 0]] - mesh.nodes[edges[:, 1]],
                axis=1,
            )

        def _build_metrics(airbox_hmax: float, airbox_hmin: float) -> dict[str, float]:
            mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[cube, cylinder],
                hints=fm.FEM(order=1, hmax=80e-9),
                study_universe={
                    "mode": "manual",
                    "size": [360e-9, 240e-9, 160e-9],
                    "center": [60e-9, 0.0, 0.0],
                    "airbox_hmax": airbox_hmax,
                    "airbox_hmin": airbox_hmin,
                },
                per_object_recipes={
                    "cube": PerObjectMeshRecipe(hmax=8e-9, hmin=3e-9),
                    "cylinder": PerObjectMeshRecipe(hmax=28e-9, hmin=8e-9),
                },
            )

            marker_by_name = {
                str(entry["geometry_name"]): int(entry["marker"])
                for entry in region_markers
            }
            self.assertEqual(set(marker_by_name), {"cube", "cylinder"})
            self.assertEqual(report.build_mode, "conformal_occ")
            self.assertFalse(report.degraded)
            self.assertTrue(
                set(report.fallbacks_triggered).issubset(
                    {
                        "conformal_occ_hxt_degenerate_retry_delaunay",
                        "conformal_occ_hxt_degenerate_retry_frontal",
                        "conformal_occ_delaunay_degenerate_retry_hxt",
                        "conformal_occ_delaunay_degenerate_retry_frontal",
                    }
                )
            )
            self.assertIn("ComponentVolumeConstant", report.used_size_field_kinds)
            cube_edges = _region_edge_lengths(mesh, marker_by_name["cube"])
            cylinder_edges = _region_edge_lengths(mesh, marker_by_name["cylinder"])
            return {
                "cube_median": float(np.percentile(cube_edges, 50)),
                "cube_p95": float(np.percentile(cube_edges, 95)),
                "cylinder_median": float(np.percentile(cylinder_edges, 50)),
                "cylinder_p95": float(np.percentile(cylinder_edges, 95)),
            }

        baseline = _build_metrics(airbox_hmax=80e-9, airbox_hmin=20e-9)
        coarse_airbox = _build_metrics(airbox_hmax=160e-9, airbox_hmin=40e-9)

        for metrics in (baseline, coarse_airbox):
            self.assertLess(metrics["cube_median"], 12e-9)
            self.assertLess(metrics["cube_p95"], 15e-9)
            self.assertGreater(metrics["cylinder_median"], 14e-9)
            self.assertLess(metrics["cylinder_median"], 31e-9)
            self.assertLess(metrics["cylinder_p95"], 50e-9)
            self.assertLess(metrics["cube_median"], metrics["cylinder_median"] * 0.75)

        self.assertLess(
            abs(baseline["cube_median"] - coarse_airbox["cube_median"]),
            1.0e-9,
        )
        self.assertLess(
            abs(baseline["cube_p95"] - coarse_airbox["cube_p95"]),
            1.0e-9,
        )
        self.assertLess(
            abs(baseline["cylinder_median"] - coarse_airbox["cylinder_median"]),
            8.0e-9,
        )
        self.assertLess(
            abs(baseline["cylinder_p95"] - coarse_airbox["cylinder_p95"]),
            10.0e-9,
        )

    def test_periodic_airbox_z_padding_preserves_magnetic_submesh_signature(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        def _build_report_signature(airbox_thickness: float) -> dict[str, object]:
            film_size = (200e-9, 200e-9, 10e-9)
            body = fm.Difference(
                base=fm.Box(size=film_size, name="periodic_film_base"),
                tool=fm.Cylinder(radius=25e-9, height=film_size[2], name="central_hole"),
                name="periodic_film",
            )
            _mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[body],
                hints=fm.FEM(order=1, hmax=120e-9),
                study_universe={
                    "mode": "manual",
                    "size": [film_size[0], film_size[1], airbox_thickness],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 120e-9,
                    "airbox_hmin": 16e-9,
                    "airbox_growth_rate": 1.5,
                    "airbox_grading": "linear",
                },
                mesh_workflow={
                    "mesh_options": {
                        "periodic_pair_ids": ["x_faces", "y_faces"],
                        "algorithm_2d": 6,
                        "algorithm_3d": ALGO_3D_DELAUNAY,
                        "smoothing_steps": 1,
                        "optimize_iters": 1,
                        "size_from_curvature": 8,
                        "narrow_regions": 1,
                    },
                    "per_geometry": [
                        {
                            "geometry": "periodic_film",
                            "bulk_hmax": 20e-9,
                            "interface_hmax": 14e-9,
                            "interface_thickness": 8e-9,
                            "transition_distance": 20e-9,
                            "edge_hmax": 12e-9,
                            "edge_thickness": 5e-9,
                            "edge_transition_distance": 12e-9,
                            "corner_hmax": 12e-9,
                            "corner_extent": 5e-9,
                            "corner_transition_distance": 10e-9,
                        }
                    ],
                },
                object_regions=[
                    {
                        "owner_object": "periodic_film",
                        "name": "hole_transition_refinement",
                        "enabled": True,
                        "shape": {
                            "kind": "cylinder",
                            "radius": 43e-9,
                            "height": film_size[2],
                            "center": [0.0, 0.0, 0.0],
                            "axis": [0.0, 0.0, 1.0],
                        },
                        "mesh_policy": {
                            "minimum_element_size": 8e-9,
                            "maximum_element_size": 14e-9,
                            "transition_distance": 14e-9,
                            "order": 1,
                        },
                    },
                    {
                        "owner_object": "periodic_film",
                        "name": "hole_edge_refinement",
                        "enabled": True,
                        "shape": {
                            "kind": "cylinder",
                            "radius": 30e-9,
                            "height": film_size[2],
                            "center": [0.0, 0.0, 0.0],
                            "axis": [0.0, 0.0, 1.0],
                        },
                        "mesh_policy": {
                            "minimum_element_size": 8e-9,
                            "maximum_element_size": 12e-9,
                            "transition_distance": 6e-9,
                            "order": 1,
                        },
                    },
                ],
            )
            marker_by_name = {
                str(entry["geometry_name"]): int(entry["marker"])
                for entry in region_markers
            }
            self.assertEqual(report.build_mode, "conformal_occ")
            self.assertFalse(report.degraded)
            self.assertEqual(marker_by_name, {"periodic_film": 1})
            signatures = report.to_dict()["magnetic_submesh_signatures"]
            self.assertEqual(len(signatures), 1)
            signature = dict(signatures[0])  # type: ignore[index]
            self.assertEqual(signature["geometry_name"], "periodic_film")
            self.assertEqual(signature["marker"], marker_by_name["periodic_film"])
            self.assertEqual(signature["coordinate_quantization_m"], 1.0e-12)
            self.assertIsInstance(signature["digest"], str)
            self.assertGreater(signature["node_count"], 0)
            self.assertGreater(signature["tetra_count"], 0)
            self.assertGreater(signature["edge_count"], 0)
            return signature

        baseline = _build_report_signature(90.0e-9)
        padded = _build_report_signature(90.1e-9)
        baseline_key = (
            baseline["node_count"],
            baseline["tetra_count"],
            baseline["edge_count"],
            baseline["digest"],
        )
        padded_key = (
            padded["node_count"],
            padded["tetra_count"],
            padded["edge_count"],
            padded["digest"],
        )
        self.assertEqual(
            baseline_key,
            padded_key,
            "magnetic submesh signature changed with exterior airbox padding: "
            f"baseline={baseline_key!r}, padded={padded_key!r}",
        )

    def test_periodic_antidot_frozen_magnetic_submesh_stays_stable_across_airbox_z_padding(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        film_size = (200e-9, 200e-9, 10e-9)
        body = fm.Difference(
            base=fm.Box(size=film_size, name="periodic_film_base"),
            tool=fm.Cylinder(radius=25e-9, height=film_size[2], name="central_hole"),
            name="periodic_film",
        )
        mesh_options = {
            "periodic_pair_ids": ["x_faces", "y_faces"],
            "algorithm_2d": 6,
            "algorithm_3d": ALGO_3D_DELAUNAY,
            "smoothing_steps": 1,
            "optimize_iters": 1,
            "size_from_curvature": 8,
            "narrow_regions": 1,
        }
        per_geometry = [
            {
                "geometry": "periodic_film",
                "bulk_hmax": 20e-9,
                "interface_hmax": 14e-9,
                "interface_thickness": 8e-9,
                "transition_distance": 20e-9,
                "edge_hmax": 12e-9,
                "edge_thickness": 5e-9,
                "edge_transition_distance": 12e-9,
                "corner_hmax": 12e-9,
                "corner_extent": 5e-9,
                "corner_transition_distance": 10e-9,
            }
        ]
        object_regions = [
            {
                "owner_object": "periodic_film",
                "name": "hole_transition_refinement",
                "enabled": True,
                "shape": {
                    "kind": "cylinder",
                    "radius": 43e-9,
                    "height": film_size[2],
                    "center": [0.0, 0.0, 0.0],
                    "axis": [0.0, 0.0, 1.0],
                },
                "mesh_policy": {
                    "minimum_element_size": 8e-9,
                    "maximum_element_size": 14e-9,
                    "transition_distance": 14e-9,
                    "order": 1,
                },
            },
            {
                "owner_object": "periodic_film",
                "name": "hole_edge_refinement",
                "enabled": True,
                "shape": {
                    "kind": "cylinder",
                    "radius": 30e-9,
                    "height": film_size[2],
                    "center": [0.0, 0.0, 0.0],
                    "axis": [0.0, 0.0, 1.0],
                },
                "mesh_policy": {
                    "minimum_element_size": 8e-9,
                    "maximum_element_size": 12e-9,
                    "transition_distance": 6e-9,
                    "order": 1,
                },
            },
        ]

        def _study_universe(airbox_thickness: float) -> dict[str, object]:
            return {
                "mode": "manual",
                "size": [film_size[0], film_size[1], airbox_thickness],
                "center": [0.0, 0.0, 0.0],
                "airbox_hmax": 120e-9,
                "airbox_hmin": 16e-9,
                "airbox_growth_rate": 1.5,
                "airbox_grading": "linear",
            }

        def _realize_frozen(airbox_thickness: float, frozen_path: Path) -> tuple[MeshData, dict[str, object]]:
            mesh, _region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[body],
                hints=fm.FEM(order=1, hmax=120e-9),
                study_universe=_study_universe(airbox_thickness),
                mesh_workflow={
                    "domain_mesh_mode": "generated_frozen_magnetic_submesh",
                    "frozen_magnetic_submesh_source": {
                        "mesh_source": str(frozen_path),
                        "region_markers": frozen_payload.region_markers,
                    },
                    "mesh_options": mesh_options,
                    "per_geometry": per_geometry,
                },
                object_regions=object_regions,
            )
            self.assertEqual(report.build_mode, "frozen_magnetic_submesh_merge")
            signatures = report.to_dict()["magnetic_submesh_signatures"]
            self.assertEqual(len(signatures), 1)
            return mesh, dict(signatures[0])  # type: ignore[index]

        baseline_mesh, baseline_markers, baseline_report = (
            realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[body],
                hints=fm.FEM(order=1, hmax=120e-9),
                study_universe=_study_universe(90.0e-9),
                mesh_workflow={
                    "mesh_options": mesh_options,
                    "per_geometry": per_geometry,
                },
                object_regions=object_regions,
            )
        )
        self.assertEqual(baseline_report.build_mode, "conformal_occ")
        self.assertFalse(baseline_report.degraded)
        frozen_payload = mesh_asset_pipeline._extract_frozen_magnetic_submesh(
            baseline_mesh,
            baseline_markers,
            geometry_name="periodic_film",
        )
        frozen_signature = dict(frozen_payload.magnetic_submesh_signatures[0])

        with tempfile.TemporaryDirectory() as tmp_dir:
            frozen_path = Path(tmp_dir) / "periodic_antidot_frozen_magnetic_submesh.npz"
            frozen_payload.mesh.save(frozen_path)
            baseline_generated, baseline_signature = _realize_frozen(90.0e-9, frozen_path)
            padded_generated, padded_signature = _realize_frozen(90.1e-9, frozen_path)

        frozen_node_count = frozen_payload.mesh.n_nodes
        frozen_element_count = frozen_payload.mesh.n_elements
        baseline_node_prefix = baseline_generated.nodes[:frozen_node_count]
        padded_node_prefix = padded_generated.nodes[:frozen_node_count]
        baseline_element_prefix = baseline_generated.elements[:frozen_element_count]
        padded_element_prefix = padded_generated.elements[:frozen_element_count]

        self.assertEqual(baseline_node_prefix.dtype, frozen_payload.mesh.nodes.dtype)
        self.assertEqual(padded_node_prefix.dtype, frozen_payload.mesh.nodes.dtype)
        self.assertEqual(baseline_element_prefix.dtype, frozen_payload.mesh.elements.dtype)
        self.assertEqual(padded_element_prefix.dtype, frozen_payload.mesh.elements.dtype)
        self.assertEqual(baseline_node_prefix.tobytes(), frozen_payload.mesh.nodes.tobytes())
        self.assertEqual(padded_node_prefix.tobytes(), frozen_payload.mesh.nodes.tobytes())
        self.assertEqual(baseline_element_prefix.tobytes(), frozen_payload.mesh.elements.tobytes())
        self.assertEqual(padded_element_prefix.tobytes(), frozen_payload.mesh.elements.tobytes())
        self.assertEqual(baseline_signature, frozen_signature)
        self.assertEqual(padded_signature, frozen_signature)
        self.assertGreater(int(np.count_nonzero(baseline_generated.element_markers == 0)), 0)
        self.assertGreater(int(np.count_nonzero(padded_generated.element_markers == 0)), 0)
        self.assertGreater(len(baseline_mesh.periodic_node_pairs), 0)
        self.assertGreater(len(baseline_generated.periodic_node_pairs), 0)
        self.assertGreater(len(padded_generated.periodic_node_pairs), 0)
        self.assertGreater(len(baseline_generated.periodic_boundary_pairs), 0)
        self.assertGreater(len(padded_generated.periodic_boundary_pairs), 0)
        self.assertEqual(
            {str(pair["pair_id"]) for pair in baseline_generated.periodic_node_pairs},
            {"x_faces", "y_faces"},
        )
        self.assertIn("periodic_node_pairs", baseline_generated.to_ir("shared_domain"))
        self.assertIn("periodic_boundary_pairs", baseline_generated.to_ir("shared_domain"))

    def test_airbox_geometric_grading_populates_distance_bands_and_diagonal(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        body = fm.Box((40e-9, 40e-9, 20e-9), name="body")
        mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[body],
            hints=fm.FEM(order=1, hmax=80e-9),
            study_universe={
                "mode": "manual",
                "size": [240e-9, 200e-9, 120e-9],
                "center": [0.0, 0.0, 0.0],
                "airbox_hmax": 80e-9,
                "airbox_hmin": 12e-9,
                "airbox_growth_rate": 1.3,
                "airbox_grading": "geometric",
            },
            per_object_recipes={
                "body": PerObjectMeshRecipe(hmax=8e-9, hmin=3e-9),
            },
        )

        self.assertEqual(region_markers, [{"geometry_name": "body", "marker": 1}])
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)

        air_mask = np.asarray(mesh.element_markers, dtype=np.int32) == 0
        air_elements = mesh.elements[air_mask]
        self.assertGreater(air_elements.shape[0], 50)

        tetra = np.asarray(mesh.nodes[air_elements], dtype=np.float64)
        centroids = tetra.mean(axis=1)
        edge_pairs = ((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3))
        mean_edge = np.mean(
            np.stack(
                [
                    np.linalg.norm(tetra[:, start] - tetra[:, end], axis=1)
                    for start, end in edge_pairs
                ],
                axis=1,
            ),
            axis=1,
        )

        object_min = np.asarray([-20e-9, -20e-9, -10e-9], dtype=np.float64)
        object_max = np.asarray([20e-9, 20e-9, 10e-9], dtype=np.float64)
        air_min = np.asarray([-120e-9, -100e-9, -60e-9], dtype=np.float64)
        air_max = np.asarray([120e-9, 100e-9, 60e-9], dtype=np.float64)
        axis_fraction = np.zeros_like(centroids)
        for axis in range(3):
            lower = centroids[:, axis] < object_min[axis]
            upper = centroids[:, axis] > object_max[axis]
            axis_fraction[lower, axis] = (
                (object_min[axis] - centroids[lower, axis])
                / (object_min[axis] - air_min[axis])
            )
            axis_fraction[upper, axis] = (
                (centroids[upper, axis] - object_max[axis])
                / (air_max[axis] - object_max[axis])
            )
        distance_fraction = np.max(axis_fraction, axis=1)

        near = distance_fraction <= 0.30
        mid = (distance_fraction > 0.30) & (distance_fraction <= 0.70)
        far = distance_fraction > 0.70
        diagonal_transition = (
            (np.count_nonzero(axis_fraction > 0.45, axis=1) >= 2)
            & (distance_fraction < 0.90)
        )

        self.assertGreater(np.count_nonzero(near), 0)
        self.assertGreater(np.count_nonzero(mid), 0)
        self.assertGreater(np.count_nonzero(far), 0)
        self.assertGreater(np.count_nonzero(diagonal_transition), 0)

        near_median = float(np.median(mean_edge[near]))
        mid_median = float(np.median(mean_edge[mid]))
        far_median = float(np.median(mean_edge[far]))
        diagonal_median = float(np.median(mean_edge[diagonal_transition]))

        self.assertLessEqual(near_median, mid_median * 1.15)
        self.assertLessEqual(mid_median, far_median * 1.25)
        self.assertLess(near_median, far_median * 0.85)
        self.assertGreater(diagonal_median, near_median)
        self.assertLess(diagonal_median, 80e-9)

    def test_airbox_realized_growth_bands_are_populated_and_monotone(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        body = fm.Box((40e-9, 40e-9, 20e-9), name="body")
        mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[body],
            hints=fm.FEM(order=1, hmax=80e-9),
            study_universe={
                "mode": "manual",
                "size": [240e-9, 200e-9, 120e-9],
                "center": [0.0, 0.0, 0.0],
                "airbox_hmax": 80e-9,
                "airbox_hmin": 12e-9,
                "airbox_growth_rate": 1.3,
                "airbox_grading": "geometric",
            },
            per_object_recipes={
                "body": PerObjectMeshRecipe(hmax=8e-9, hmin=3e-9),
            },
        )

        self.assertEqual(region_markers, [{"geometry_name": "body", "marker": 1}])
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)

        air_mask = np.asarray(mesh.element_markers, dtype=np.int32) == 0
        air_elements = mesh.elements[air_mask]
        self.assertGreater(air_elements.shape[0], 50)

        centroids = np.asarray(mesh.nodes[air_elements], dtype=np.float64).mean(axis=1)
        sizes = characteristic_tet_size(mesh.nodes, air_elements)
        distances = distance_to_box(
            centroids,
            np.asarray([-20e-9, -20e-9, -10e-9], dtype=np.float64),
            np.asarray([20e-9, 20e-9, 10e-9], dtype=np.float64),
        )

        assert_monotone_p95_growth(
            self,
            distances,
            sizes,
            np.asarray([0.0, 12e-9, 24e-9, 45e-9, 75e-9, 120e-9]),
            tolerance_ratio=1.35,
        )
        near = distances <= 24e-9
        far = distances >= 60e-9
        self.assertGreater(np.count_nonzero(near), 0)
        self.assertGreater(np.count_nonzero(far), 0)
        far_median = float(np.median(sizes[far]))
        self.assertLess(abs(far_median - 80e-9), abs(far_median - 8e-9))

    def test_growth_rate_warns_only_when_no_air_cell_can_grow(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        box = fm.Box((64e-9, 32e-9, 16e-9), name="body")
        cylinder = fm.Cylinder(radius=16e-9, height=16e-9, name="body")

        def build(rate=None, *, body=box, interface=None, direct=False, airbox_hmax=64e-9, **air):
            universe = {
                "mode": "manual", "size": [256e-9, 192e-9, 128e-9],
                "center": [0.0, 0.0, 0.0], "airbox_hmax": airbox_hmax,
                "airbox_growth_rate": rate, **air,
            }
            with warnings.catch_warnings(record=True) as caught:
                warnings.simplefilter("always")
                mesh, _ = realize_fem_domain_mesh_asset(
                    [body],
                    fm.FEM(order=1, hmax=16e-9),
                    study_universe={k: v for k, v in universe.items() if v is not None},
                    mesh_workflow={
                        "per_geometry": [interface] if interface else [],
                        "single_geometry_occ_direct": direct,
                    },
                )
            return mesh, sum("has no effect" in str(w.message) for w in caught)

        # Without an air minimum, the air starts at the size of the body.
        for direct in (False, True):
            for rate in (1.2, 1.7):
                with self.subTest(direct=direct, rate=rate):
                    implicit, warned = build(rate, direct=direct)
                    explicit, _ = build(rate, direct=direct, airbox_hmin=16e-9)
                    self.assertEqual(warned, 0)
                    np.testing.assert_array_equal(implicit.nodes, explicit.nodes)
                    np.testing.assert_array_equal(implicit.cell_nodes, explicit.cell_nodes)

        # The warning is true in each case: the rate changes no node and no cell.
        for flat in (
            {"airbox_hmin": 64e-9},
            {"airbox_hmax": None},
            {"airbox_hmax": 16e-9},
            {"airbox_hmax": None, "airbox_hmin": 40e-9},
            {"airbox_hmin": 64e-9, "airbox_narrow_region_resolution": 2.0},
            {"airbox_hmax": 16e-9, "airbox_curvature_factor": 0.3},
            {"airbox_hmax": 16e-9, "airbox_curvature_factor": 5.0, "body": cylinder},
        ):
            with self.subTest(flat=flat):
                slow, slow_warned = build(1.2, **flat)
                fast, fast_warned = build(1.7, **flat)
                self.assertEqual((slow_warned, fast_warned), (1, 1))
                np.testing.assert_array_equal(slow.nodes, fast.nodes)
                np.testing.assert_array_equal(slow.cell_nodes, fast.cell_nodes)
        # A script that sets no rate has no setting to warn about.
        self.assertEqual(build(airbox_hmin=64e-9)[1], 0)

        # Without a warning, a slower growth rate gives more nodes. The interface and
        # curvature cases have no other reason to grow.
        shell = {"geometry": "body", "mode": "custom", "hmax": 16e-9, "interface_hmax": 8e-9}
        for graded in (
            {},
            {"direct": True},
            {"airbox_hmin": 16e-9},
            {"airbox_hmax": None, "airbox_hmin": 8e-9},
            {"airbox_hmin": 64e-9, "interface": shell},
            {"airbox_hmax": 16e-9, "interface": shell, "direct": True},
            {"airbox_hmax": 16e-9, "airbox_curvature_factor": 0.3, "body": cylinder},
        ):
            with self.subTest(graded=graded):
                slow, slow_warned = build(1.2, **graded)
                fast, fast_warned = build(1.7, **graded)
                self.assertEqual((slow_warned, fast_warned), (0, 0))
                self.assertGreater(slow.n_nodes, fast.n_nodes)

    def test_concatenated_stl_fallback_grades_the_air_from_the_smallest_body(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        left = fm.Box((32e-9, 32e-9, 16e-9), name="left")
        right = fm.Box((32e-9, 32e-9, 16e-9), name="right").translate((64e-9, 0.0, 0.0))
        failure = {"side_effect": RuntimeError("forced failure")}
        for bodies in ([left], [left, right]):
            nodes = []
            for rate in (1.2, 1.7):
                with patch(
                    "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ", **failure
                ), patch(
                    "fullmag.meshing.asset_pipeline.generate_shared_domain_mesh_from_components",
                    **failure,
                ):
                    mesh, _, report = realize_fem_domain_mesh_asset_from_components_with_report(
                        bodies,
                        fm.FEM(order=1, hmax=16e-9),
                        study_universe={
                            "mode": "manual", "size": [320e-9, 192e-9, 128e-9],
                            "center": [32e-9, 0.0, 0.0], "airbox_hmax": 64e-9,
                            "airbox_growth_rate": rate,
                        },
                    )
                self.assertEqual(report.build_mode, "concatenated_stl_fallback")
                nodes.append(mesh.n_nodes)
            with self.subTest(bodies=len(bodies)):
                self.assertGreater(nodes[0], nodes[1])

    def test_airbox_edge_corner_plumes_refine_near_film_perimeter(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        body = fm.Box((80e-9, 40e-9, 10e-9), name="film")
        mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[body],
            hints=fm.FEM(order=1, hmax=70e-9),
            study_universe={
                "mode": "manual",
                "size": [240e-9, 160e-9, 80e-9],
                "center": [0.0, 0.0, 0.0],
                "airbox_hmax": 70e-9,
                "airbox_hmin": 10e-9,
                "airbox_growth_rate": 1.35,
                "airbox_grading": "geometric",
            },
            mesh_workflow={
                "per_geometry": [
                    {
                        "geometry": "film",
                        "bulk_hmax": "20e-9",
                        "edge_hmax": "12e-9",
                        "edge_thickness": "10e-9",
                        "edge_transition_distance": "30e-9",
                        "corner_hmax": "10e-9",
                        "corner_extent": "8e-9",
                        "corner_transition_distance": "24e-9",
                        "transition_growth": 1.35,
                    },
                ],
            },
        )

        self.assertEqual(region_markers, [{"geometry_name": "film", "marker": 1}])
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)
        self.assertIn("EdgeDistanceThreshold", report.used_size_field_kinds)
        self.assertIn("CornerDistanceThreshold", report.used_size_field_kinds)

        air_mask = np.asarray(mesh.element_markers, dtype=np.int32) == 0
        air_elements = mesh.elements[air_mask]
        centroids = np.asarray(mesh.nodes[air_elements], dtype=np.float64).mean(axis=1)
        sizes = characteristic_tet_size(mesh.nodes, air_elements)

        outside_x = np.maximum(np.abs(centroids[:, 0]) - 40e-9, 0.0)
        outside_y = np.maximum(np.abs(centroids[:, 1]) - 20e-9, 0.0)
        outside_z = np.maximum(np.abs(centroids[:, 2]) - 5e-9, 0.0)
        lateral_gap = np.hypot(outside_x, outside_y)
        near_perimeter = (
            (lateral_gap > 0.0)
            & (lateral_gap <= 8e-9)
            & (outside_z <= 6e-9)
        )
        far_in_plane = (lateral_gap >= 35e-9) & (outside_z <= 18e-9)

        self.assertGreater(np.count_nonzero(near_perimeter), 0)
        self.assertGreater(np.count_nonzero(far_in_plane), 0)
        near_p95 = float(np.percentile(sizes[near_perimeter], 95))
        far_median = float(np.median(sizes[far_in_plane]))
        self.assertLessEqual(near_p95, 18e-9)
        self.assertLess(near_p95, far_median)

    def test_box_air_side_edge_corner_refinement_materializes(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        body = fm.Box((48e-9, 24e-9, 12e-9), name="body")
        mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[body],
            hints=fm.FEM(order=1, hmax=50e-9),
            study_universe={
                "mode": "manual",
                "size": [160e-9, 100e-9, 60e-9],
                "center": [0.0, 0.0, 0.0],
                "airbox_hmax": 50e-9,
                "airbox_hmin": 8e-9,
                "airbox_growth_rate": 1.35,
                "airbox_grading": "geometric",
            },
            mesh_workflow={
                "per_geometry": [
                    {
                        "geometry": "body",
                        "bulk_hmax": "16e-9",
                        "edge_hmax": "5e-9",
                        "edge_thickness": "5e-9",
                        "edge_transition_distance": "20e-9",
                        "corner_hmax": "4e-9",
                        "corner_extent": "4e-9",
                        "corner_transition_distance": "16e-9",
                        "transition_growth": 1.35,
                    },
                ],
            },
        )

        self.assertEqual(region_markers, [{"geometry_name": "body", "marker": 1}])
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)
        self.assertGreater(mesh.n_nodes, 0)
        self.assertGreater(np.count_nonzero(np.asarray(mesh.element_markers) == 0), 0)
        self.assertGreater(np.count_nonzero(np.asarray(mesh.element_markers) == 1), 0)
        self.assertIn("ComponentVolumeConstant", report.used_size_field_kinds)
        self.assertIn("ComponentRestrictedBox", report.used_size_field_kinds)
        self.assertIn("EdgeDistanceThreshold", report.used_size_field_kinds)
        self.assertIn("CornerDistanceThreshold", report.used_size_field_kinds)

        realized_by_kind = {
            field["kind"]: field
            for field in report.to_dict()["size_fields_realized"]  # type: ignore[index]
        }
        self.assertEqual(realized_by_kind["EdgeDistanceThreshold"]["status"], "applied")
        self.assertEqual(realized_by_kind["CornerDistanceThreshold"]["status"], "applied")

        stats = mesh.to_ir("shared_domain")["mesh_statistics"]
        scopes_by_role = {scope["role"]: scope for scope in stats["scopes"]}  # type: ignore[index]
        self.assertGreater(scopes_by_role["air"]["element_count"], 0)
        self.assertGreater(scopes_by_role["domain"]["element_count"], 0)

    def test_flat_arch_thin_film_materialization_records_provenance_and_partitions(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        waveguide = fm.ArchWaveguide(
            length=100e-9,
            width=40e-9,
            height=2e-9,
            arch_height=0.0,
            name="waveguide",
        )

        mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[waveguide],
            hints=fm.FEM(order=1, hmax=80e-9),
            study_universe={
                "mode": "manual",
                "size": [220e-9, 140e-9, 60e-9],
                "center": [0.0, 0.0, 0.0],
                "airbox_hmax": 80e-9,
                "airbox_hmin": 18e-9,
            },
            mesh_workflow={
                "mesh_options": {
                    "mesh_strategy": "thin_film_tetrahedral",
                    "through_thickness_elements": 1,
                    "compute_quality": False,
                    "per_element_quality": False,
                },
                "per_geometry": [
                    {
                        "geometry": "waveguide",
                        "bulk_hmax": "20e-9",
                        "interface_hmax": "14e-9",
                        "interface_thickness": "4e-9",
                        "transition_distance": "24e-9",
                    },
                ],
            },
        )

        self.assertEqual(region_markers, [{"geometry_name": "waveguide", "marker": 1}])
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)
        self.assertLess(mesh.n_elements, 20000)
        self.assertGreater(np.count_nonzero(np.asarray(mesh.element_markers) == 0), 0)
        self.assertGreater(np.count_nonzero(np.asarray(mesh.element_markers) == 1), 0)

        statuses = {
            (entry["kind"], entry["scope"]): entry
            for entry in report.to_dict()["operation_statuses"]  # type: ignore[index]
        }
        thin_film = statuses[("thin_film", "waveguide")]
        self.assertEqual(thin_film["status"], "applied")
        self.assertEqual(thin_film["actual_method"], "feature_aware_tetrahedral")
        self.assertIn("ComponentVolumeConstant", report.used_size_field_kinds)
        self.assertIn("AxisAlignedBoxDistanceThreshold", report.used_size_field_kinds)
        self.assertNotIn("EdgeDistanceThreshold", report.used_size_field_kinds)
        self.assertNotIn("CornerDistanceThreshold", report.used_size_field_kinds)

    def test_occ_shared_domain_skips_stl_surface_preparation(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        left = fm.Box((100e-9, 80e-9, 40e-9), name="left")
        right = fm.Translate(
            fm.Cylinder(radius=50e-9, height=40e-9, name="right_base"),
            (180e-9, 0.0, 0.0),
            name="right",
        )
        study_universe = {
            "mode": "manual",
            "size": [600e-9, 500e-9, 300e-9],
            "center": [80e-9, 0.0, 0.0],
            "airbox_hmax": 120e-9,
            "airbox_hmin": 20e-9,
        }

        with patch(
            "fullmag.meshing.asset_pipeline._geometry_to_trimesh",
            side_effect=AssertionError("OCC shared-domain path must not prepare STL surfaces"),
        ):
            mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[left, right],
                hints=fm.FEM(order=1, hmax=120e-9),
                study_universe=study_universe,
                per_object_recipes={
                    "left": PerObjectMeshRecipe(hmax=20e-9),
                    "right": PerObjectMeshRecipe(hmax=25e-9),
                },
            )

        self.assertGreater(mesh.n_elements, 0)
        self.assertEqual(len(region_markers), 2)
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)

    def test_single_occ_shared_domain_skips_stl_surface_preparation(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        waveguide = fm.ArchWaveguide(
            length=180e-9,
            width=60e-9,
            height=4e-9,
            arch_height=0.0,
            name="waveguide",
        )

        with patch(
            "fullmag.meshing.asset_pipeline._geometry_to_trimesh",
            side_effect=AssertionError("single OCC shared-domain path must not prepare STL surfaces"),
        ):
            mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[waveguide],
                hints=fm.FEM(order=1, hmax=40e-9),
                study_universe={
                    "mode": "manual",
                    "size": [500e-9, 300e-9, 160e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 120e-9,
                    "airbox_hmin": 30e-9,
                },
                per_object_recipes={
                    "waveguide": PerObjectMeshRecipe(hmax=20e-9, hmin=5e-9),
                },
            )

        self.assertGreater(mesh.n_elements, 0)
        self.assertEqual(region_markers, [{"geometry_name": "waveguide", "marker": 1}])
        self.assertEqual(report.build_mode, "conformal_occ")
        self.assertFalse(report.degraded)


class RegionMeshPolicyTests(unittest.TestCase):
    def test_conformal_box_region_gets_distinct_domain_marker(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        owner = fm.Box(size=(100e-9, 100e-9, 100e-9), name="owner")
        mesh, parent_markers, report = (
            realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[owner],
                hints=fm.FEM(order=1, hmax=30e-9),
                study_universe={
                    "mode": "manual",
                    "size": [220e-9, 220e-9, 220e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 60e-9,
                },
                object_regions=[
                    {
                        "region_id": "owner:core",
                        "owner_object": "owner",
                        "owner_geometry_name": "owner",
                        "name": "core",
                        "enabled": True,
                        "frame": "object",
                        "realization_policy": "conformal",
                        "shape": {
                            "kind": "box",
                            "size": [40e-9, 40e-9, 40e-9],
                            "center": [0.0, 0.0, 0.0],
                        },
                    }
                ],
            )
        )

        parent_marker = int(parent_markers[0]["marker"])
        self.assertEqual(
            report.object_region_markers,
            [{"geometry_name": "owner:core", "marker": 2}],
        )
        marker_values = set(int(value) for value in mesh.element_markers)
        self.assertIn(parent_marker, marker_values)
        self.assertIn(2, marker_values)
        self.assertGreater(np.count_nonzero(mesh.element_markers == 2), 0)

    def test_conformal_region_interface_is_not_exported_as_boundary_face(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        owner = fm.Box(size=(100e-9, 100e-9, 100e-9), name="owner")
        mesh, _parent_markers, _report = (
            realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[owner],
                hints=fm.FEM(order=1, hmax=30e-9),
                study_universe={
                    "mode": "manual",
                    "size": [220e-9, 220e-9, 220e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 60e-9,
                },
                object_regions=[
                    {
                        "region_id": "owner:core",
                        "owner_object": "owner",
                        "owner_geometry_name": "owner",
                        "name": "core",
                        "enabled": True,
                        "frame": "object",
                        "realization_policy": "conformal",
                        "shape": {
                            "kind": "box",
                            "size": [40e-9, 40e-9, 40e-9],
                            "center": [0.0, 0.0, 0.0],
                        },
                    }
                ],
            )
        )

        face_to_markers: dict[tuple[int, int, int], set[int]] = {}
        for element, marker in zip(mesh.elements, mesh.element_markers, strict=True):
            a, b, c, d = (int(node) for node in element)
            for face in ((a, b, c), (a, b, d), (a, c, d), (b, c, d)):
                face_to_markers.setdefault(tuple(sorted(face)), set()).add(int(marker))

        leaked_internal_faces = [
            face
            for face in mesh.boundary_faces
            if len(face_to_markers.get(tuple(sorted(int(node) for node in face)), set())) > 1
            and all(
                marker > 0
                for marker in face_to_markers[tuple(sorted(int(node) for node in face))]
            )
        ]
        self.assertEqual(
            leaked_internal_faces,
            [],
            "region/parent interfaces are internal material-continuity surfaces, not physical boundary faces",
        )

    def test_conformal_cylinder_region_gets_distinct_domain_marker(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        owner = fm.Box(size=(100e-9, 100e-9, 100e-9), name="owner")
        mesh, _parent_markers, report = (
            realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[owner],
                hints=fm.FEM(order=1, hmax=30e-9),
                study_universe={
                    "mode": "manual",
                    "size": [220e-9, 220e-9, 220e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 60e-9,
                },
                object_regions=[
                    {
                        "region_id": "owner:cylinder",
                        "owner_object": "owner",
                        "owner_geometry_name": "owner",
                        "name": "cylinder",
                        "enabled": True,
                        "frame": "object",
                        "realization_policy": "conformal",
                        "shape": {
                            "kind": "cylinder",
                            "radius": 20e-9,
                            "height": 50e-9,
                            "center": [0.0, 0.0, 0.0],
                            "axis": [0.0, 1.0, 0.0],
                        },
                    }
                ],
            )
        )

        self.assertEqual(
            report.object_region_markers,
            [{"geometry_name": "owner:cylinder", "marker": 2}],
        )
        self.assertGreater(np.count_nonzero(mesh.element_markers == 2), 0)

    def test_inherited_cylinder_region_does_not_create_domain_marker(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        owner = fm.Box(size=(100e-9, 100e-9, 100e-9), name="owner")
        mesh, _parent_markers, report = (
            realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[owner],
                hints=fm.FEM(order=1, hmax=30e-9),
                study_universe={
                    "mode": "manual",
                    "size": [220e-9, 220e-9, 220e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 60e-9,
                },
                object_regions=[
                    {
                        "region_id": "owner:cylinder",
                        "owner_object": "owner",
                        "owner_geometry_name": "owner",
                        "name": "cylinder",
                        "enabled": True,
                        "frame": "object",
                        "realization_policy": "inherit",
                        "shape": {
                            "kind": "cylinder",
                            "radius": 20e-9,
                            "height": 50e-9,
                            "center": [0.0, 0.0, 0.0],
                            "axis": [0.0, 1.0, 0.0],
                        },
                    }
                ],
            )
        )

        self.assertEqual(
            report.object_region_markers,
            [],
        )
        self.assertEqual(np.count_nonzero(mesh.element_markers == 2), 0)
        self.assertGreater(np.count_nonzero(mesh.element_markers == 1), 0)

    def test_conformal_region_is_clipped_to_owner_csg_topology(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        owner = fm.Difference(
            base=fm.Box(size=(300e-9, 1000e-9, 30e-9)),
            tool=fm.Cylinder(radius=30e-9, height=30e-9),
            name="owner",
        )
        mesh, _parent_markers, report = (
            realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[owner],
                hints=fm.FEM(order=1, hmax=50e-9),
                study_universe={
                    "mode": "manual",
                    "size": [700e-9, 1400e-9, 180e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 150e-9,
                },
                object_regions=[
                    {
                        "region_id": "owner:hole_refinement",
                        "owner_object": "owner",
                        "owner_geometry_name": "owner",
                        "name": "hole_refinement",
                        "enabled": True,
                        "frame": "object",
                        "realization_policy": "conformal",
                        "shape": {
                            "kind": "cylinder",
                            "radius": 60e-9,
                            "height": 30e-9,
                            "center": [0.0, 0.0, 0.0],
                            "axis": [0.0, 0.0, 1.0],
                        },
                    }
                ],
            )
        )

        self.assertEqual(
            report.object_region_markers,
            [{"geometry_name": "owner:hole_refinement", "marker": 2}],
        )
        self.assertGreater(np.count_nonzero(mesh.element_markers == 2), 0)
        self.assertGreater(np.count_nonzero(mesh.element_markers == 1), 0)

    def test_conformal_region_outside_owner_is_rejected(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        owner = fm.Box(size=(100e-9, 100e-9, 100e-9), name="owner")
        with self.assertRaisesRegex(
            ValueError,
            "must be fully contained inside its owner geometry",
        ):
            realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[owner],
                hints=fm.FEM(order=1, hmax=30e-9),
                study_universe={
                    "mode": "manual",
                    "size": [300e-9, 300e-9, 300e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 60e-9,
                },
                object_regions=[
                    {
                        "region_id": "owner:oversized",
                        "owner_object": "owner",
                        "owner_geometry_name": "owner",
                        "name": "oversized",
                        "enabled": True,
                        "frame": "object",
                        "realization_policy": "conformal",
                        "shape": {
                            "kind": "box",
                            "size": [140e-9, 40e-9, 40e-9],
                            "center": [0.0, 0.0, 0.0],
                        },
                    }
                ],
            )

    def test_overlapping_conformal_regions_are_rejected(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        owner = fm.Box(size=(100e-9, 100e-9, 100e-9), name="owner")
        with self.assertRaisesRegex(
            ValueError,
            "does not support overlapping regions 'owner:outer' and 'owner:inner'",
        ):
            realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[owner],
                hints=fm.FEM(order=1, hmax=30e-9),
                study_universe={
                    "mode": "manual",
                    "size": [220e-9, 220e-9, 220e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 60e-9,
                },
                object_regions=[
                    {
                        "region_id": "owner:outer",
                        "owner_object": "owner",
                        "owner_geometry_name": "owner",
                        "name": "outer",
                        "enabled": True,
                        "frame": "object",
                        "realization_policy": "conformal",
                        "shape": {
                            "kind": "box",
                            "size": [60e-9, 60e-9, 60e-9],
                            "center": [0.0, 0.0, 0.0],
                        },
                    },
                    {
                        "region_id": "owner:inner",
                        "owner_object": "owner",
                        "owner_geometry_name": "owner",
                        "name": "inner",
                        "enabled": True,
                        "frame": "object",
                        "realization_policy": "conformal",
                        "shape": {
                            "kind": "box",
                            "size": [30e-9, 30e-9, 30e-9],
                            "center": [0.0, 0.0, 0.0],
                        },
                    },
                ],
            )

    def test_region_mesh_policy_owner_alias_matches_geometry_name(self) -> None:
        waveguide = fm.ArchWaveguide(
            length=180e-9,
            width=60e-9,
            height=4e-9,
            arch_height=0.0,
            name="waveguide_geom",
        )
        object_regions = [
            {
                "owner_object": "waveguide",
                "enabled": True,
                "shape": {
                    "kind": "cylinder",
                    "radius": 10e-9,
                    "height": 20e-9,
                    "center": [0.0, 0.0, 0.0],
                    "axis": [0.0, 0.0, 1.0],
                },
                "mesh_policy": {
                    "maximum_element_size": 2e-9,
                    "minimum_element_size": 1e-9,
                    "transition_distance": 5e-9,
                    "order": 1,
                },
            }
        ]

        fields = _build_field_stack(
            [waveguide],
            default_hmax=50e-9,
            per_geometry=[{"geometry": "waveguide", "hmax": 10e-9}],
            object_regions=object_regions,
        )

        region_fields = [
            field for field in fields
            if field.get("params", {}).get("Source") == "region_mesh_policy"
        ]
        self.assertEqual(len(region_fields), 1)
        self.assertEqual(region_fields[0]["kind"], "ComponentRestrictedGradedCylinder")
        self.assertEqual(region_fields[0]["params"]["GeometryName"], "waveguide_geom")
        self.assertEqual(region_fields[0]["params"]["VOut"], 10e-9)

    def test_region_minimum_element_size_does_not_become_global_hmin(self) -> None:
        geometry = fm.Box(100e-9, 100e-9, 20e-9, name="owner")
        mesh_options = _mesh_options_from_runtime_metadata(
            {"mesh_options": {}},
            geometries=[geometry],
            default_hmax=30e-9,
            component_aware=True,
            object_regions=[
                {
                    "region_id": "owner:core",
                    "owner_object": "owner",
                    "enabled": True,
                    "shape": {
                        "kind": "box",
                        "size": [20e-9, 20e-9, 10e-9],
                        "center": [0.0, 0.0, 0.0],
                    },
                    "mesh_policy": {
                        "minimum_element_size": 2e-9,
                        "maximum_element_size": 8e-9,
                        "transition_distance": 5e-9,
                        "order": 1,
                    },
                }
            ],
        )
        self.assertIsNone(mesh_options.hmin)
        region_lower = [
            field
            for field in mesh_options.lower_bound_fields
            if field.get("params", {}).get("Source") == "region_mesh_policy"
        ]
        self.assertEqual(len(region_lower), 1)
        self.assertEqual(region_lower[0]["kind"], "ComponentRegionLowerBound")
        self.assertEqual(region_lower[0]["params"]["RegionId"], "owner:core")
        self.assertEqual(region_lower[0]["params"]["ShapeKind"], "box")
        self.assertEqual(region_lower[0]["params"]["MinimumElementSize"], 2e-9)
        self.assertNotIn("TransitionDistance", region_lower[0]["params"])
        region_upper = [
            field
            for field in mesh_options.size_fields
            if field.get("params", {}).get("Source") == "region_mesh_policy"
        ]
        self.assertEqual(len(region_upper), 1)
        self.assertEqual(region_upper[0]["kind"], "ComponentRestrictedGradedBox")
        self.assertEqual(region_upper[0]["params"]["TransitionDistance"], 5e-9)
        self.assertEqual(
            region_upper[0]["params"]["RegionId"],
            region_lower[0]["params"]["RegionId"],
        )

    def test_per_body_lower_bounds_do_not_reduce_explicit_global_hmin(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="right")
        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "mesh_options": {"hmin": 1e-9},
                "per_geometry": [
                    {"geometry": "left", "minimum_element_size": 4e-9},
                    {"geometry": "right", "minimum_element_size": 6e-9},
                ],
            },
            geometries=[left, right],
            default_hmax=30e-9,
            component_aware=True,
            per_object_recipes={
                "left": PerObjectMeshRecipe(hmin=5e-9),
                "right": PerObjectMeshRecipe(hmin=7e-9),
            },
        )

        self.assertEqual(mesh_options.hmin, 1e-9)
        self.assertEqual(
            {
                field["params"]["GeometryName"]: field["params"]["MinimumElementSize"]
                for field in mesh_options.lower_bound_fields
                if field["kind"] == "ComponentVolumeLowerBound"
            },
            {"left": 5e-9, "right": 7e-9},
        )

    def test_per_geometry_lower_bounds_bind_to_current_standalone_geometry(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="left_geom")
        mesh_workflow = {
            "per_geometry": [
                {"geometry": "left", "minimum_element_size": 4e-9},
                {"geometry": "left_geom", "minimum_element_size": 6e-9},
            ]
        }
        owner_geometry_names = (left.geometry_name, right.geometry_name)

        standalone_options = {
            geometry.geometry_name: _mesh_options_from_runtime_metadata(
                mesh_workflow,
                geometries=[geometry],
                default_hmax=30e-9,
                component_aware=True,
                owner_geometry_names=owner_geometry_names,
            )
            for geometry in (left, right)
        }
        self.assertEqual(
            {
                name: {
                    field["params"]["GeometryName"]: field["params"]["MinimumElementSize"]
                    for field in options.lower_bound_fields
                    if field["kind"] == "ComponentVolumeLowerBound"
                }
                for name, options in standalone_options.items()
            },
            {"left": {"left": 4e-9}, "left_geom": {"left_geom": 6e-9}},
        )

        shared_options = _mesh_options_from_runtime_metadata(
            mesh_workflow,
            geometries=[left, right],
            default_hmax=30e-9,
            component_aware=True,
        )
        self.assertEqual(
            {
                field["params"]["GeometryName"]: field["params"]["MinimumElementSize"]
                for field in shared_options.lower_bound_fields
                if field["kind"] == "ComponentVolumeLowerBound"
            },
            {"left": 4e-9, "left_geom": 6e-9},
        )

    def test_per_object_recipe_lower_bound_does_not_cross_geometry_alias(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="left_geom")
        owner_geometry_names = (left.geometry_name, right.geometry_name)
        recipe = {"left": PerObjectMeshRecipe(hmin=5e-9)}

        standalone_options = {
            geometry.geometry_name: _mesh_options_from_runtime_metadata(
                {"per_geometry": []},
                geometries=[geometry],
                default_hmax=30e-9,
                component_aware=True,
                per_object_recipes=recipe,
                owner_geometry_names=owner_geometry_names,
            )
            for geometry in (left, right)
        }
        self.assertEqual(
            {
                name: {
                    field["params"]["GeometryName"]: field["params"]["MinimumElementSize"]
                    for field in options.lower_bound_fields
                    if field["kind"] == "ComponentVolumeLowerBound"
                }
                for name, options in standalone_options.items()
            },
            {"left": {"left": 5e-9}, "left_geom": {}},
        )

    def test_per_geometry_hmax_fields_follow_canonical_owner_scope(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="left_geom")
        owner_geometry_names = (left.geometry_name, right.geometry_name)
        mesh_workflow = {
            "per_geometry": [
                {"geometry": "left", "hmax": 10e-9},
                {"geometry": "left_geom", "hmax": 20e-9},
            ]
        }

        def bulk_targets(options):
            return sorted(
                (
                    field["params"]["GeometryName"],
                    field["params"]["VIn"],
                )
                for field in options.size_fields
                if field["kind"] == "ComponentVolumeConstant"
            )

        standalone = {
            geometry.geometry_name: _mesh_options_from_runtime_metadata(
                mesh_workflow,
                geometries=[geometry],
                default_hmax=50e-9,
                component_aware=True,
                owner_geometry_names=owner_geometry_names,
            )
            for geometry in (left, right)
        }
        self.assertEqual(
            {name: bulk_targets(options) for name, options in standalone.items()},
            {"left": [("left", 10e-9)], "left_geom": [("left_geom", 20e-9)]},
        )

        shared = _mesh_options_from_runtime_metadata(
            mesh_workflow,
            geometries=[left, right],
            default_hmax=50e-9,
            component_aware=True,
        )
        self.assertEqual(
            bulk_targets(shared),
            [("left", 10e-9), ("left_geom", 20e-9)],
        )

        foreign_only = _mesh_options_from_runtime_metadata(
            {"per_geometry": [{"geometry": "left_geom", "hmax": 20e-9}]},
            geometries=[left],
            default_hmax=50e-9,
            component_aware=True,
            owner_geometry_names=owner_geometry_names,
        )
        self.assertEqual(bulk_targets(foreign_only), [])

        foreign_policy_for_left_geom = _mesh_options_from_runtime_metadata(
            {"per_geometry": [{"geometry": "left", "hmax": 10e-9}]},
            geometries=[right],
            default_hmax=50e-9,
            component_aware=True,
            owner_geometry_names=owner_geometry_names,
        )
        self.assertEqual(bulk_targets(foreign_policy_for_left_geom), [])

        first_alias_wins = _mesh_options_from_runtime_metadata(
            {
                "per_geometry": [
                    {"geometry": "left", "hmax": 10e-9},
                    {"geometry": "left_geom", "hmax": 20e-9},
                ]
            },
            geometries=[left],
            default_hmax=50e-9,
            component_aware=True,
            owner_geometry_names=(left.geometry_name,),
        )
        self.assertEqual(bulk_targets(first_alias_wins), [("left", 10e-9)])

    def test_per_geometry_hmax_owner_binding_rejects_unknown_and_ambiguous(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="right")
        with self.assertRaisesRegex(
            ValueError,
            "mesh_size_field_owner_binding_missing.*owner='typo'",
        ):
            _mesh_options_from_runtime_metadata(
                {"per_geometry": [{"geometry": "typo", "hmax": 10e-9}]},
                geometries=[left],
                default_hmax=50e-9,
                component_aware=True,
                owner_geometry_names=(left.geometry_name, right.geometry_name),
            )

        owner = fm.Box(100e-9, 100e-9, 20e-9, name="owner")
        nested_alias = fm.Box(100e-9, 100e-9, 20e-9, name="owner_geom_geom")
        with self.assertRaisesRegex(
            ValueError,
            "mesh_geometry_owner_binding_ambiguous.*owner='owner_geom'",
        ):
            _mesh_options_from_runtime_metadata(
                {"per_geometry": [{"geometry": "owner_geom", "hmax": 10e-9}]},
                geometries=[owner],
                default_hmax=50e-9,
                component_aware=True,
                owner_geometry_names=(owner.geometry_name, nested_alias.geometry_name),
            )

    def test_per_geometry_missing_owner_reason_requires_active_lower_bound(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="right")
        owner_roster = (left.geometry_name, right.geometry_name)

        general_cases = [
            [{"geometry": "typo", "hmax": 10e-9}],
            [
                {
                    "geometry": "typo",
                    "hmax": 10e-9,
                    "minimum_element_size": 0.0,
                }
            ],
            [
                {
                    "geometry": "typo",
                    "hmax": 10e-9,
                    "minimum_element_size": 0.0,
                    "hmin": 4e-9,
                }
            ],
            [
                {
                    "geometry": "typo",
                    "hmax": 10e-9,
                    "minimum_element_size": None,
                    "hmin": 0.0,
                }
            ],
            [
                {"geometry": "left", "minimum_element_size": 4e-9},
                {"geometry": "typo", "hmax": 10e-9},
            ],
        ]
        for per_geometry in general_cases:
            with self.subTest(per_geometry=per_geometry):
                with self.assertRaisesRegex(
                    ValueError,
                    "mesh_size_field_owner_binding_missing.*owner='typo'",
                ):
                    _mesh_options_from_runtime_metadata(
                        {"per_geometry": per_geometry},
                        geometries=[left],
                        default_hmax=30e-9,
                        component_aware=True,
                        owner_geometry_names=owner_roster,
                    )

        lower_bound_cases = [
            [{"geometry": "typo", "minimum_element_size": 4e-9}],
            [
                {
                    "geometry": "typo",
                    "minimum_element_size": None,
                    "hmin": 4e-9,
                }
            ],
            [
                {"geometry": "left", "minimum_element_size": 4e-9},
                {"geometry": "typo", "hmin": 4e-9},
            ],
        ]
        for per_geometry in lower_bound_cases:
            with self.subTest(per_geometry=per_geometry):
                with self.assertRaisesRegex(
                    ValueError,
                    "mesh_lower_bound_owner_binding_missing.*owner='typo'",
                ):
                    _mesh_options_from_runtime_metadata(
                        {"per_geometry": per_geometry},
                        geometries=[left],
                        default_hmax=30e-9,
                        component_aware=True,
                        owner_geometry_names=owner_roster,
                    )

    def test_per_object_asset_builder_threads_full_geometry_owner_roster(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="right")
        owner_roster = (left.geometry_name, right.geometry_name)
        observed: list[tuple[str, tuple[str, ...] | None]] = []

        def realize(_geometry, _hints, **kwargs):
            observed.append(
                (_geometry.geometry_name, kwargs.get("_owner_geometry_names"))
            )
            return SimpleNamespace(
                n_nodes=4,
                n_elements=1,
                n_boundary_faces=4,
                to_ir=lambda mesh_name: {"mesh_name": mesh_name},
            )

        with (
            patch.object(problem_model, "_fem_mesh_cache_dir", return_value=None),
            patch("fullmag.meshing.realize_fem_mesh_asset", side_effect=realize),
            patch.object(
                mesh_asset_pipeline,
                "_drop_degenerate_tetrahedra",
                side_effect=lambda mesh, **_kwargs: mesh,
            ),
            patch.object(fullmag_core, "validate_mesh_ir", return_value=True),
        ):
            assets = build_geometry_assets_for_request(
                requested_backend=BackendTarget.FEM,
                geometries=[left, right],
                discretization=fm.DiscretizationHints(
                    fem=fm.FEM(order=1, hmax=30e-9)
                ),
                mesh_workflow={
                    "per_geometry": [
                        {"geometry": "left", "minimum_element_size": 4e-9},
                        {"geometry": "right", "minimum_element_size": 6e-9},
                    ]
                },
            )

        self.assertEqual(
            observed,
            [("left", owner_roster), ("right", owner_roster)],
        )
        self.assertEqual(
            [entry["geometry_name"] for entry in assets["fem_mesh_assets"]],
            ["left", "right"],
        )

    def test_per_object_mesh_cache_key_includes_owner_roster_and_avoids_stale_hit(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="left_geom")
        hints = fm.FEM(order=1, hmax=30e-9)
        mesh_workflow = {
            "per_geometry": [
                {"geometry": "left_geom", "minimum_element_size": 5e-9}
            ]
        }
        legacy_roster = (left.geometry_name,)
        current_roster = (left.geometry_name, right.geometry_name)
        legacy_key = problem_model._fem_mesh_cache_key(
            left,
            hints,
            mesh_workflow=mesh_workflow,
            owner_geometry_names=legacy_roster,
        )
        current_key = problem_model._fem_mesh_cache_key(
            left,
            hints,
            mesh_workflow=mesh_workflow,
            owner_geometry_names=current_roster,
        )
        self.assertNotEqual(legacy_key, current_key)

        rebuilt: list[str] = []
        fake_mesh = SimpleNamespace(
            n_nodes=4,
            n_elements=1,
            n_boundary_faces=4,
            to_ir=lambda mesh_name: {"mesh_name": mesh_name},
        )

        def realize(geometry, _hints, **_kwargs):
            rebuilt.append(geometry.geometry_name)
            return fake_mesh

        with tempfile.TemporaryDirectory() as tmp_dir:
            cache_dir = Path(tmp_dir)
            (cache_dir / f"{legacy_key}.npz").write_bytes(b"old roster mesh")
            with (
                patch.object(
                    problem_model,
                    "_fem_mesh_cache_dir",
                    return_value=cache_dir,
                ),
                patch("fullmag.meshing.realize_fem_mesh_asset", side_effect=realize),
                patch.object(
                    mesh_asset_pipeline.MeshData,
                    "load",
                    return_value=fake_mesh,
                ) as cached_load,
                patch.object(problem_model, "_save_fem_mesh_cache_atomically"),
                patch.object(
                    mesh_asset_pipeline,
                    "_drop_degenerate_tetrahedra",
                    side_effect=lambda mesh, **_kwargs: mesh,
                ),
                patch.object(fullmag_core, "validate_mesh_ir", return_value=True),
            ):
                build_geometry_assets_for_request(
                    requested_backend=BackendTarget.FEM,
                    geometries=[left, right],
                    discretization=fm.DiscretizationHints(fem=hints),
                    mesh_workflow=mesh_workflow,
                )

        cached_load.assert_not_called()
        self.assertEqual(rebuilt, ["left", "left_geom"])

    def test_old_per_object_mesh_cache_version_is_not_reused_after_hmax_fix(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="left_geom")
        hints = fm.FEM(order=1, hmax=30e-9)
        owner_roster = (left.geometry_name, right.geometry_name)
        mesh_workflow = {
            "per_geometry": [
                {"geometry": "left", "hmax": 10e-9},
                {"geometry": "left_geom", "hmax": 20e-9},
            ]
        }
        with patch.object(problem_model, "_FEM_MESH_CACHE_VERSION", "v8"):
            old_right_key = problem_model._fem_mesh_cache_key(
                right,
                hints,
                mesh_workflow=mesh_workflow,
                owner_geometry_names=owner_roster,
            )
        current_right_key = problem_model._fem_mesh_cache_key(
            right,
            hints,
            mesh_workflow=mesh_workflow,
            owner_geometry_names=owner_roster,
        )
        self.assertNotEqual(old_right_key, current_right_key)

        rebuilt: list[str] = []
        fake_mesh = SimpleNamespace(
            n_nodes=4,
            n_elements=1,
            n_boundary_faces=4,
            to_ir=lambda mesh_name: {"mesh_name": mesh_name},
        )

        def realize(geometry, _hints, **_kwargs):
            rebuilt.append(geometry.geometry_name)
            return fake_mesh

        with tempfile.TemporaryDirectory() as tmp_dir:
            cache_dir = Path(tmp_dir)
            (cache_dir / f"{old_right_key}.npz").write_bytes(b"old hmax semantics")
            with (
                patch.object(
                    problem_model,
                    "_fem_mesh_cache_dir",
                    return_value=cache_dir,
                ),
                patch("fullmag.meshing.realize_fem_mesh_asset", side_effect=realize),
                patch.object(
                    mesh_asset_pipeline.MeshData,
                    "load",
                    return_value=fake_mesh,
                ) as cached_load,
                patch.object(problem_model, "_save_fem_mesh_cache_atomically"),
                patch.object(
                    mesh_asset_pipeline,
                    "_drop_degenerate_tetrahedra",
                    side_effect=lambda mesh, **_kwargs: mesh,
                ),
                patch.object(fullmag_core, "validate_mesh_ir", return_value=True),
            ):
                build_geometry_assets_for_request(
                    requested_backend=BackendTarget.FEM,
                    geometries=[left, right],
                    discretization=fm.DiscretizationHints(fem=hints),
                    mesh_workflow=mesh_workflow,
                )

        cached_load.assert_not_called()
        self.assertEqual(rebuilt, ["left", "left_geom"])

    def test_standalone_owner_roster_rejects_unknown_and_ambiguous_names(self) -> None:
        left = fm.Box(100e-9, 100e-9, 20e-9, name="left")
        right = fm.Box(100e-9, 100e-9, 20e-9, name="right")
        with self.assertRaisesRegex(
            ValueError,
            "mesh_lower_bound_owner_binding_missing.*owner='typo'",
        ):
            _mesh_options_from_runtime_metadata(
                {
                    "per_geometry": [
                        {"geometry": "typo", "minimum_element_size": 4e-9}
                    ]
                },
                geometries=[left],
                default_hmax=30e-9,
                component_aware=True,
                owner_geometry_names=(left.geometry_name, right.geometry_name),
            )

        alias_collision = fm.Box(100e-9, 100e-9, 20e-9, name="left_geom")
        no_policy_options = _mesh_options_from_runtime_metadata(
            {"per_geometry": []},
            geometries=[left, alias_collision],
            default_hmax=30e-9,
            component_aware=True,
        )
        self.assertEqual(no_policy_options.lower_bound_fields, [])

        ambiguous_left = fm.Box(100e-9, 100e-9, 20e-9, name="owner")
        nested_alias = fm.Box(100e-9, 100e-9, 20e-9, name="owner_geom_geom")
        with self.assertRaisesRegex(
            ValueError,
            "mesh_geometry_owner_binding_ambiguous.*owner='owner_geom'",
        ):
            _mesh_options_from_runtime_metadata(
                {
                    "per_geometry": [
                        {"geometry": "owner_geom", "minimum_element_size": 4e-9}
                    ]
                },
                geometries=[ambiguous_left],
                default_hmax=30e-9,
                component_aware=True,
                owner_geometry_names=("owner", nested_alias.geometry_name),
            )

    def test_per_geometry_geometry_name_alias_is_preserved_for_lower_bounds(self) -> None:
        geometry = fm.Box(100e-9, 100e-9, 20e-9, name="owner")
        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "per_geometry": [
                    {"geometry_name": "owner_geom", "minimum_element_size": 5e-9}
                ]
            },
            geometries=[geometry],
            default_hmax=30e-9,
            component_aware=True,
        )

        self.assertEqual(len(mesh_options.lower_bound_fields), 1)
        self.assertEqual(
            mesh_options.lower_bound_fields[0]["params"]["GeometryName"],
            "owner",
        )
        self.assertEqual(
            mesh_options.lower_bound_fields[0]["params"]["MinimumElementSize"],
            5e-9,
        )

    def test_explicit_body_minimum_without_matching_geometry_fails_closed(self) -> None:
        geometry = fm.Box(100e-9, 100e-9, 20e-9, name="owner")
        cases = [
            {
                "metadata": {
                    "per_geometry": [
                        {"geometry_name": "missing", "minimum_element_size": 5e-9}
                    ]
                },
                "geometries": [geometry],
            },
            {
                "metadata": {"per_geometry": []},
                "geometries": [],
                "recipes": {"missing": PerObjectMeshRecipe(hmin=5e-9)},
            },
            {
                "metadata": {"per_geometry": []},
                "geometries": [geometry],
                "recipes": {"missing": PerObjectMeshRecipe(hmin=5e-9)},
            },
        ]
        for case in cases:
            with self.subTest(case=case):
                with self.assertRaisesRegex(
                    ValueError,
                    "mesh_lower_bound_owner_binding_missing",
                ):
                    _mesh_options_from_runtime_metadata(
                        case["metadata"],  # type: ignore[arg-type]
                        geometries=case["geometries"],  # type: ignore[arg-type]
                        default_hmax=30e-9,
                        component_aware=True,
                        per_object_recipes=case.get("recipes"),  # type: ignore[arg-type]
                    )

        with self.assertRaisesRegex(
            ValueError,
            "mesh_geometry_owner_binding_missing.*owner='missing'",
        ):
            _mesh_options_from_runtime_metadata(
                {"per_geometry": []},
                geometries=[geometry],
                default_hmax=30e-9,
                component_aware=True,
                per_object_recipes={
                    "missing": PerObjectMeshRecipe(hmax=5e-9)
                },
            )

    def test_region_lower_bound_is_emitted_without_an_upper_target(self) -> None:
        geometry = fm.Box(100e-9, 100e-9, 20e-9, name="owner")
        mesh_options = _mesh_options_from_runtime_metadata(
            {"mesh_options": {}},
            geometries=[geometry],
            default_hmax=30e-9,
            component_aware=True,
            object_regions=[
                {
                    "region_id": "owner:floor-only",
                    "owner_object": "owner",
                    "enabled": True,
                    "shape": {
                        "kind": "cylinder",
                        "radius": 12e-9,
                        "height": 8e-9,
                        "center": [0.0, 0.0, 0.0],
                        "axis": [0.0, 0.0, 1.0],
                    },
                    "mesh_policy": {"minimum_element_size": 4e-9},
                }
            ],
        )

        self.assertIsNone(mesh_options.hmin)
        self.assertFalse(
            any(
                field.get("params", {}).get("Source") == "region_mesh_policy"
                for field in mesh_options.size_fields
            )
        )
        self.assertEqual(len(mesh_options.lower_bound_fields), 1)
        self.assertEqual(mesh_options.lower_bound_fields[0]["params"]["RegionId"], "owner:floor-only")
        self.assertEqual(mesh_options.lower_bound_fields[0]["params"]["ShapeKind"], "cylinder")
        self.assertEqual(mesh_options.lower_bound_fields[0]["params"]["MinimumElementSize"], 4e-9)

    def test_apply_mesh_options_composes_scoped_floors_with_upper_and_air_lower(self) -> None:
        gmsh = _RecordingGmsh()
        body_a = {
            "kind": "ComponentVolumeLowerBound",
            "params": {
                "GeometryName": "body-a",
                "MinimumElementSize": 5e-9,
                "Source": "per_geometry_mesh_policy",
            },
        }
        body_b = {
            "kind": "ComponentVolumeLowerBound",
            "params": {
                "GeometryName": "body-b",
                "MinimumElementSize": 9e-9,
                "Source": "per_geometry_mesh_policy",
            },
        }
        region_a = {
            "kind": "ComponentRegionLowerBound",
            "params": {
                "GeometryName": "body-a",
                "RegionId": "body-a:core",
                "ShapeKind": "cylinder",
                "Center": [0.0, 0.0, 0.0],
                "Radius": 12e-9,
                "Height": 10e-9,
                "Axis": [0.0, 0.0, 1.0],
                "MinimumElementSize": 8e-9,
                "Source": "region_mesh_policy",
            },
        }
        options = MeshOptions(
            hmin=2e-9,
            size_fields=[
                {
                    "kind": "Box",
                    "params": {
                        "VIn": 3e-9,
                        "VOut": 20e-9,
                        "XMin": -50e-9,
                        "XMax": 50e-9,
                        "YMin": -50e-9,
                        "YMax": 50e-9,
                        "ZMin": -10e-9,
                        "ZMax": 10e-9,
                    },
                }
            ],
            lower_bound_fields=[body_a, body_b, region_a],
        )

        _apply_mesh_options(
            gmsh,
            hmax=20e-9,
            order=1,
            opts=options,
            hscale=1e6,
            preexisting_lower_bound_field_ids=[99],
            component_volume_tags={"body-a": [11], "body-b": [22]},
        )

        fields = gmsh.field
        self.assertEqual(fields.numbers[(1, "VIn")], 3e-3)
        body_fields = {
            tuple(fields.numbers[(field_id, "VolumesList")]): field_id
            for field_id, kind in fields.kinds.items()
            if kind == "Constant"
            and fields.numbers.get((field_id, "VIn")) in {5e-3, 9e-3}
        }
        self.assertEqual(fields.numbers[(body_fields[(11.0,)], "VOut")], 0.0)
        self.assertEqual(fields.numbers[(body_fields[(22.0,)], "VOut")], 0.0)
        self.assertEqual(fields.numbers[(body_fields[(11.0,)], "VIn")], 5e-3)
        self.assertEqual(fields.numbers[(body_fields[(22.0,)], "VIn")], 9e-3)

        cylinder_ids = [
            field_id for field_id, kind in fields.kinds.items() if kind == "Cylinder"
        ]
        self.assertEqual(len(cylinder_ids), 2)
        self.assertEqual(
            [fields.numbers[(field_id, "ZCenter")] for field_id in cylinder_ids],
            [-5e-3, 5e-3],
        )
        self.assertEqual(
            [fields.numbers[(field_id, "ZAxis")] for field_id in cylinder_ids],
            [10e-3, -10e-3],
        )
        self.assertTrue(
            all(fields.numbers[(field_id, "VOut")] == 0.0 for field_id in cylinder_ids)
        )
        self.assertNotIn("Thickness", {name for _, name in fields.numbers})

        region_math_id = next(
            field_id for field_id, kind in fields.kinds.items() if kind == "MathEval"
        )
        region_expr = fields.strings[(region_math_id, "F")]
        self.assertIn("Min(F", region_expr)
        self.assertIn("0.008", region_expr)
        self.assertIn("*F", region_expr)
        owner_masks = [
            field_id
            for field_id, kind in fields.kinds.items()
            if kind == "Constant"
            and fields.numbers.get((field_id, "VIn")) == 1.0
        ]
        self.assertEqual(len(owner_masks), 1)
        self.assertEqual(fields.numbers[(owner_masks[0], "VolumesList")], [11.0])
        self.assertEqual(fields.numbers[(owner_masks[0], "VOut")], 0.0)

        lower_max = next(
            field_id
            for field_id, kind in fields.kinds.items()
            if kind == "Max" and 99.0 in fields.numbers.get((field_id, "FieldsList"), [])
        )
        self.assertIn(
            region_math_id,
            fields.numbers[(lower_max, "FieldsList")],
        )
        final_max = next(
            field_id
            for field_id, kind in fields.kinds.items()
            if kind == "Max"
            and fields.numbers.get((field_id, "FieldsList")) == [1.0, float(lower_max)]
        )
        self.assertEqual(fields.background, final_max)

    def test_mixed_v2_airbox_grading_scopes_far_air_and_body_targets(self) -> None:
        gmsh = _RecordingGmsh()
        h_inner, h_outer = _configure_disconnected_mixed_v2_mesh_size_fields(
            gmsh,
            interface_surface_tags=[101, 102],
            air_volume_tags=[30, 31],
            body_volume_targets={
                "box": ([11], 20e-9),
                "ring": ([22], 25e-9),
            },
            object_bounds_min_m=(-1e-6, -0.3e-6, 0.0),
            object_bounds_max_m=(1e-6, 0.3e-6, 0.31e-6),
            airbox_bounds_min_m=(-1.4e-6, -1.05e-6, -0.6e-6),
            airbox_bounds_max_m=(1.4e-6, 1.05e-6, 0.6e-6),
            box_hmax_m=20e-9,
            ring_hmax_m=25e-9,
            airbox=AirboxOptions(
                minimum_element_size=10e-9,
                maximum_element_size=500e-9,
            ),
            options=MeshOptions(),
            scale=1e6,
        )

        self.assertEqual(h_inner, 10e-9)
        self.assertEqual(h_outer, 500e-9)
        self.assertEqual(
            gmsh.option_values["Mesh.CharacteristicLengthMax"],
            0.5,
        )
        self.assertEqual(gmsh.option_values["Mesh.MeshSizeFromPoints"], 0.0)
        self.assertEqual(gmsh.option_values["Mesh.MeshSizeExtendFromBoundary"], 0.0)

        body_constants = {
            tuple(gmsh.field.numbers[(field_id, "VolumesList")]): field_id
            for field_id, kind in gmsh.field.kinds.items()
            if kind == "Constant"
            and gmsh.field.numbers.get((field_id, "VolumesList")) in ([11.0], [22.0])
        }
        self.assertEqual(
            gmsh.field.numbers[(body_constants[(11.0,)], "VIn")],
            0.02,
        )
        self.assertAlmostEqual(
            gmsh.field.numbers[(body_constants[(22.0,)], "VIn")],
            0.025,
        )
        self.assertEqual(
            gmsh.field.numbers[(body_constants[(11.0,)], "VOut")],
            0.5,
        )
        self.assertEqual(
            gmsh.field.numbers[(body_constants[(22.0,)], "VOut")],
            0.5,
        )

        air_restricts = [
            field_id
            for field_id, kind in gmsh.field.kinds.items()
            if kind == "Restrict"
            and gmsh.field.numbers.get((field_id, "VolumesList")) == [30.0, 31.0]
        ]
        self.assertEqual(len(air_restricts), 1)
        distance_fields = [
            field_id
            for field_id, kind in gmsh.field.kinds.items()
            if kind == "Distance"
        ]
        self.assertEqual(len(distance_fields), 1)
        self.assertEqual(
            gmsh.field.numbers[(distance_fields[0], "SurfacesList")],
            [101.0, 102.0],
        )
        self.assertIsNotNone(gmsh.field.background)

    def test_swept_airbox_hmax_is_scaled_with_body_hmax(self) -> None:
        scale = 1e6
        body_hmax_scaled = 20e-9 * scale
        airbox_hmax_scaled = _scaled_airbox_maximum_element_size(
            AirboxOptions(maximum_element_size=40e-9),
            scale=scale,
        )
        self.assertEqual(airbox_hmax_scaled, 40e-3)

        gmsh = _RecordingGmsh()
        _apply_mesh_options(
            gmsh,
            body_hmax_scaled,
            1,
            MeshOptions(),
            hscale=scale,
            airbox_maximum_element_size=airbox_hmax_scaled,
        )

        self.assertEqual(
            max(body_hmax_scaled, airbox_hmax_scaled),
            40e-3,
        )
        self.assertAlmostEqual(
            gmsh.option_values["Mesh.CharacteristicLengthMax"],
            40e-3,
        )

    def test_apply_mesh_options_runs_lower_only_and_requires_exact_owner_binding(self) -> None:
        lower = {
            "kind": "ComponentRegionLowerBound",
            "params": {
                "GeometryName": "body-a",
                "RegionId": "body-a:core",
                "ShapeKind": "box",
                "Center": [0.0, 0.0, 0.0],
                "Size": [20e-9, 20e-9, 10e-9],
                "MinimumElementSize": 4e-9,
                "Source": "region_mesh_policy",
            },
        }
        gmsh = _RecordingGmsh()
        _apply_mesh_options(
            gmsh,
            hmax=20e-9,
            order=1,
            opts=MeshOptions(lower_bound_fields=[lower]),
            preexisting_lower_bound_field_ids=[77],
            component_volume_tags={"body-a": [11]},
        )

        self.assertEqual(gmsh.field.kinds[4], "MathEval")
        self.assertAlmostEqual(float(gmsh.field.strings[(4, "F")]), 20e-9)
        self.assertEqual(gmsh.field.kinds[5], "Max")
        self.assertEqual(gmsh.field.numbers[(5, "FieldsList")], [77.0, 3.0])
        self.assertEqual(gmsh.field.kinds[6], "Max")
        self.assertEqual(gmsh.field.numbers[(6, "FieldsList")], [4.0, 5.0])
        self.assertEqual(gmsh.field.background, 6)
        self.assertEqual(gmsh.option_values["Mesh.MeshSizeFromPoints"], 0.0)

        missing_owner = _RecordingGmsh()
        with self.assertRaisesRegex(
            ValueError,
            "mesh_lower_bound_owner_binding_missing",
        ):
            _apply_mesh_options(
                missing_owner,
                hmax=20e-9,
                order=1,
                opts=MeshOptions(
                    lower_bound_fields=[
                        {
                            "kind": "ComponentVolumeLowerBound",
                            "params": {
                                "GeometryName": "body-a",
                                "MinimumElementSize": 5e-9,
                            },
                        }
                    ]
                ),
            )

    def test_apply_mesh_options_scopes_spherical_region_floor(self) -> None:
        gmsh = _RecordingGmsh()
        lower = {
            "kind": "ComponentRegionLowerBound",
            "params": {
                "GeometryName": "body-a",
                "RegionId": "body-a:sphere",
                "ShapeKind": "sphere",
                "Center": [1e-9, 2e-9, 3e-9],
                "Radius": 6e-9,
                "MinimumElementSize": 2e-9,
                "Source": "region_mesh_policy",
            },
        }

        _apply_mesh_options(
            gmsh,
            hmax=20e-9,
            order=1,
            opts=MeshOptions(lower_bound_fields=[lower]),
            hscale=1e6,
            component_volume_tags={"body-a": [11]},
        )

        ball_id = next(
            field_id for field_id, kind in gmsh.field.kinds.items() if kind == "Ball"
        )
        self.assertEqual(gmsh.field.numbers[(ball_id, "VIn")], 2e-3)
        self.assertEqual(gmsh.field.numbers[(ball_id, "VOut")], 0.0)
        self.assertEqual(gmsh.field.numbers[(ball_id, "Radius")], 6e-3)
        math_id = next(
            field_id for field_id, kind in gmsh.field.kinds.items() if kind == "MathEval"
        )
        self.assertIn("F", gmsh.field.strings[(math_id, "F")])

    def test_scoped_lower_bounds_route_curvature_through_upper_field_stack(self) -> None:
        gmsh = _RecordingGmsh()
        lower = {
            "kind": "ComponentVolumeLowerBound",
            "params": {
                "GeometryName": "body-a",
                "MinimumElementSize": 5e-9,
                "Source": "per_geometry_mesh_policy",
            },
        }
        with patch(
            "fullmag.meshing._gmsh_fields._add_curvature_surface_field",
            return_value=77,
        ) as curvature_field:
            _apply_mesh_options(
                gmsh,
                hmax=20e-9,
                order=1,
                opts=MeshOptions(size_from_curvature=8, lower_bound_fields=[lower]),
                component_volume_tags={"body-a": [11]},
            )

        curvature_field.assert_called_once()
        self.assertEqual(gmsh.option_values["Mesh.MeshSizeFromCurvature"], 0.0)
        final_max = max(gmsh.field.kinds)
        self.assertEqual(gmsh.field.kinds[final_max], "Max")
        self.assertEqual(gmsh.field.numbers[(final_max, "FieldsList")], [77.0, 1.0])
        self.assertEqual(gmsh.field.background, final_max)

    def test_region_mesh_policy_rejects_unsupported_local_order(self) -> None:
        geometry = fm.Box(100e-9, 100e-9, 20e-9, name="owner")
        with self.assertRaisesRegex(
            ValueError,
            "region_mesh_policy_order_unsupported.*requested_order=2",
        ):
            _build_field_stack(
                [geometry],
                default_hmax=30e-9,
                per_geometry=[],
                object_regions=[
                    {
                        "region_id": "owner:quadratic",
                        "owner_object": "owner",
                        "enabled": True,
                        "shape": {
                            "kind": "box",
                            "size": [20e-9, 20e-9, 10e-9],
                            "center": [0.0, 0.0, 0.0],
                        },
                        "mesh_policy": {
                            "maximum_element_size": 8e-9,
                            "order": 2,
                        },
                    }
                ],
            )

        for mesh_policy in (
            {"minimum_element_size": 4e-9, "order": 2},
            {"order": 2},
        ):
            with self.subTest(mesh_policy=mesh_policy):
                with self.assertRaisesRegex(
                    ValueError,
                    "region_mesh_policy_order_unsupported.*requested_order=2",
                ):
                    _mesh_options_from_runtime_metadata(
                        {"mesh_options": {}},
                        geometries=[geometry],
                        default_hmax=30e-9,
                        component_aware=True,
                        object_regions=[
                            {
                                "region_id": "owner:unsupported-order",
                                "owner_object": "owner",
                                "enabled": True,
                                "shape": {
                                    "kind": "box",
                                    "size": [20e-9, 20e-9, 10e-9],
                                    "center": [0.0, 0.0, 0.0],
                                },
                                "mesh_policy": mesh_policy,
                            }
                        ],
                    )

    def test_difference_hole_region_mesh_policy_builds_local_refinement_field(self) -> None:
        hole_radius = 50e-9
        geometry = fm.Difference(
            base=fm.Box(300e-9, 1000e-9, 30e-9),
            tool=fm.Cylinder(radius=hole_radius, height=30e-9),
            name="permalloy_box",
        )
        object_regions = [
            {
                "owner_object": "permalloy_box",
                "name": "hole_refinement",
                "enabled": True,
                "shape": {
                    "kind": "cylinder",
                    "radius": hole_radius + 30e-9,
                    "height": 30e-9,
                    "center": [0.0, 0.0, 0.0],
                    "axis": [0.0, 0.0, 1.0],
                },
                "mesh_policy": {
                    "minimum_element_size": 2e-9,
                    "maximum_element_size": 5e-9,
                    "transition_distance": 30e-9,
                    "order": 1,
                },
            }
        ]

        fields = _build_field_stack(
            [geometry],
            default_hmax=50e-9,
            per_geometry=[{"geometry": "permalloy_box", "hmax": 50e-9}],
            object_regions=object_regions,
        )

        region_fields = [
            field
            for field in fields
            if field.get("params", {}).get("Source") == "region_mesh_policy"
        ]
        self.assertEqual(len(region_fields), 1)
        self.assertEqual(region_fields[0]["kind"], "ComponentRestrictedGradedCylinder")
        self.assertEqual(region_fields[0]["params"]["GeometryName"], "permalloy_box")
        self.assertEqual(region_fields[0]["params"]["Radius"], hole_radius + 30e-9)
        self.assertEqual(region_fields[0]["params"]["VIn"], 5e-9)
        self.assertEqual(region_fields[0]["params"]["MinimumElementSize"], 2e-9)
        self.assertEqual(region_fields[0]["params"]["TransitionDistance"], 30e-9)

    def test_runtime_mesh_options_uses_direct_object_regions_for_local_refinement(self) -> None:
        hole_radius = 50e-9
        geometry = fm.Difference(
            base=fm.Box(300e-9, 1000e-9, 30e-9),
            tool=fm.Cylinder(radius=hole_radius, height=30e-9),
            name="permalloy_box",
        )
        object_regions = [
            {
                "owner_object": "permalloy_box",
                "name": "hole_refinement",
                "enabled": True,
                "shape": {
                    "kind": "cylinder",
                    "radius": hole_radius + 30e-9,
                    "height": 30e-9,
                    "center": [0.0, 0.0, 0.0],
                    "axis": [0.0, 0.0, 1.0],
                },
                "mesh_policy": {
                    "minimum_element_size": 2e-9,
                    "maximum_element_size": 5e-9,
                    "transition_distance": 30e-9,
                    "order": 1,
                },
            }
        ]

        mesh_options = _mesh_options_from_runtime_metadata(
            {"per_geometry": [{"geometry": "permalloy_box", "hmax": 50e-9}]},
            geometries=[geometry],
            default_hmax=50e-9,
            object_regions=object_regions,
        )

        region_fields = [
            field
            for field in mesh_options.size_fields
            if field.get("params", {}).get("Source") == "region_mesh_policy"
        ]
        self.assertEqual(len(region_fields), 1)
        self.assertEqual(region_fields[0]["kind"], "ComponentRestrictedGradedCylinder")
        self.assertEqual(region_fields[0]["params"]["GeometryName"], "permalloy_box")
        self.assertEqual(region_fields[0]["params"]["Radius"], hole_radius + 30e-9)
        self.assertEqual(region_fields[0]["params"]["VIn"], 5e-9)

    def test_region_local_refinement_stays_local_to_size_field(self) -> None:
        hole_radius = 25e-9
        geometry = fm.Difference(
            base=fm.Box(200e-9, 200e-9, 10e-9),
            tool=fm.Cylinder(radius=hole_radius, height=10e-9),
            name="periodic_antidot_film",
        )
        object_regions = [
            {
                "owner_object": "periodic_antidot_film",
                "name": "hole_transition_refinement",
                "enabled": True,
                "shape": {
                    "kind": "cylinder",
                    "radius": 43e-9,
                    "height": 10e-9,
                    "center": [0.0, 0.0, 0.0],
                    "axis": [0.0, 0.0, 1.0],
                },
                "mesh_policy": {
                    "minimum_element_size": 0.15e-9,
                    "maximum_element_size": 1e-9,
                    "transition_distance": 3e-9,
                    "order": 1,
                },
            }
        ]

        mesh_options = _mesh_options_from_runtime_metadata(
            {
                "per_geometry": [
                    {
                        "geometry": "periodic_antidot_film",
                        "minimum_element_size": 3e-9,
                        "maximum_element_size": 8e-9,
                    }
                ]
            },
            geometries=[geometry],
            default_hmax=100e-9,
            object_regions=object_regions,
        )

        self.assertIsNone(mesh_options.hmin)
        body_lower = [
            field
            for field in mesh_options.lower_bound_fields
            if field.get("params", {}).get("Source") == "per_geometry_mesh_policy"
        ]
        self.assertEqual(len(body_lower), 1)
        self.assertEqual(body_lower[0]["params"]["MinimumElementSize"], 3e-9)
        region_fields = [
            field
            for field in mesh_options.size_fields
            if field.get("params", {}).get("Source") == "region_mesh_policy"
        ]
        self.assertEqual(len(region_fields), 1)
        self.assertEqual(region_fields[0]["params"]["MinimumElementSize"], 0.15e-9)

    def test_region_mesh_policy_fields_and_axes(self) -> None:
        # Create waveguide geometry
        waveguide = fm.ArchWaveguide(
            length=180e-9,
            width=60e-9,
            height=4e-9,
            arch_height=0.0,
            name="waveguide",
        )

        # We will mock the object_regions input parameter to _build_field_stack
        # 1. Graded Cylinder along Z-axis
        # 2. Graded Cylinder along arbitrary axis [1, 0, 0]
        # 3. Non-graded Cylinder along Y-axis [0, 1, 0]
        # 4. Box and Sphere
        object_regions = [
            {
                "owner_object": "waveguide",
                "enabled": True,
                "shape": {
                    "kind": "cylinder",
                    "radius": 10e-9,
                    "height": 20e-9,
                    "center": [0.0, 0.0, 0.0],
                    "axis": [0.0, 0.0, 1.0],
                },
                "mesh_policy": {
                    "maximum_element_size": 2e-9,
                    "minimum_element_size": 1e-9,
                    "transition_distance": 5e-9,
                    "order": 1,
                }
            },
            {
                "owner_object": "waveguide",
                "enabled": True,
                "shape": {
                    "kind": "cylinder",
                    "radius": 15e-9,
                    "height": 30e-9,
                    "center": [5e-9, 10e-9, 2e-9],
                    "axis": [1.0, 0.0, 0.0],
                },
                "mesh_policy": {
                    "maximum_element_size": 3e-9,
                    "minimum_element_size": 1.5e-9,
                    "transition_distance": 8e-9,
                    "order": 1,
                }
            },
            {
                "owner_object": "waveguide",
                "enabled": True,
                "shape": {
                    "kind": "cylinder",
                    "radius": 20e-9,
                    "height": 40e-9,
                    "center": [0.0, 0.0, 0.0],
                    "axis": [0.0, 1.0, 0.0],
                },
                "mesh_policy": {
                    "maximum_element_size": 4e-9,
                }
            },
            {
                "owner_object": "waveguide",
                "enabled": True,
                "shape": {
                    "kind": "box",
                    "size": [10e-9, 10e-9, 10e-9],
                    "center": [0.0, 0.0, 0.0],
                },
                "mesh_policy": {
                    "maximum_element_size": 2e-9,
                    "transition_distance": 5e-9,
                }
            },
            {
                "owner_object": "waveguide",
                "enabled": True,
                "shape": {
                    "kind": "sphere",
                    "radius": 8e-9,
                    "center": [0.0, 0.0, 0.0],
                },
                "mesh_policy": {
                    "maximum_element_size": 2e-9,
                    "transition_distance": 4e-9,
                }
            }
        ]

        fields = _build_field_stack(
            [waveguide],
            default_hmax=50e-9,
            per_geometry=[],
            object_regions=object_regions,
        )

        region_fields = [f for f in fields if f.get("params", {}).get("Source") == "region_mesh_policy"]
        self.assertEqual(len(region_fields), 5)

        graded_z = [f for f in region_fields if f["kind"] == "ComponentRestrictedGradedCylinder" and f["params"]["Axis"] == [0.0, 0.0, 1.0]][0]
        self.assertEqual(graded_z["params"]["MinimumElementSize"], 1e-9)
        self.assertEqual(graded_z["params"]["Order"], 1)

        graded_x = [f for f in region_fields if f["kind"] == "ComponentRestrictedGradedCylinder" and f["params"]["Axis"] == [1.0, 0.0, 0.0]][0]
        self.assertEqual(graded_x["params"]["MinimumElementSize"], 1.5e-9)
        self.assertEqual(graded_x["params"]["Order"], 1)

        non_graded_y = [f for f in region_fields if f["kind"] == "ComponentRestrictedCylinder"][0]
        self.assertEqual(non_graded_y["params"]["Axis"], [0.0, 1.0, 0.0])

        for i, rf in enumerate(region_fields):
            if i < 4:
                rf["_gmsh_status"] = "applied"
            else:
                rf["_gmsh_status"] = "ignored"

        lower_fields = _build_scoped_lower_bound_fields(
            [waveguide],
            per_geometry=[],
            per_object_recipes=None,
            object_regions=object_regions,
        )
        for lower_field in lower_fields:
            lower_field["_gmsh_status"] = "applied"

        mesh_workflow = {
            "mesh_options": {
                "scene_problem_patch": {
                    "object_regions": object_regions
                }
            }
        }

        report = _build_shared_domain_build_report(
            [waveguide],
            fm.FEM(order=1, hmax=20e-9),
            airbox=AirboxOptions(maximum_element_size=100e-9),
            mesh_workflow=mesh_workflow,
            per_object_recipes=None,
            size_fields=fields,
            lower_bound_fields=lower_fields,
            region_markers=[],
            build_mode="conformal_occ",
            fallbacks_triggered=[],
            mesh_options=MeshOptions(),
        )

        self.assertEqual(report.authored_regions_count, 5)
        self.assertEqual(report.realized_regions_count, 4)

    def test_shared_domain_report_separates_region_upper_and_lower_status(self) -> None:
        geometry = fm.Box(100e-9, 100e-9, 20e-9, name="owner")
        object_regions = [
            {
                "region_id": "owner:core",
                "owner_object": "owner",
                "enabled": True,
                "shape": {"kind": "box", "size": [20e-9] * 3},
                "mesh_policy": {
                    "maximum_element_size": 3e-9,
                    "minimum_element_size": 1.5e-9,
                },
            },
            {
                "region_id": "owner:floor-only",
                "owner_object": "owner",
                "enabled": True,
                "shape": {"kind": "sphere", "radius": 8e-9},
                "mesh_policy": {"minimum_element_size": 4e-9},
            },
        ]
        mesh_workflow = {
            "mesh_options": {
                "scene_problem_patch": {"object_regions": object_regions}
            }
        }
        upper_fields = [
            {
                "kind": "ComponentRestrictedGradedBox",
                "params": {
                    "GeometryName": "owner",
                    "RegionId": "owner:core",
                    "Source": "region_mesh_policy",
                    "MinimumElementSize": 1.5e-9,
                    "VIn": 3e-9,
                },
                "_gmsh_status": "applied",
                "_gmsh_field_id": 4,
            }
        ]
        lower_fields = [
            {
                "kind": "ComponentRegionLowerBound",
                "params": {
                    "GeometryName": "owner",
                    "RegionId": "owner:core",
                    "Source": "region_mesh_policy",
                    "MinimumElementSize": 1.5e-9,
                },
                "_gmsh_status": "rejected",
                "_gmsh_reason": "mesh_lower_bound_owner_binding_missing",
            },
            {
                "kind": "ComponentRegionLowerBound",
                "params": {
                    "GeometryName": "owner",
                    "RegionId": "owner:floor-only",
                    "Source": "region_mesh_policy",
                    "MinimumElementSize": 4e-9,
                },
                "_gmsh_status": "applied",
                "_gmsh_field_id": 9,
            },
        ]

        report = _build_shared_domain_build_report(
            [geometry],
            fm.FEM(order=1, hmax=20e-9),
            airbox=None,
            mesh_workflow=mesh_workflow,
            per_object_recipes=None,
            size_fields=upper_fields,
            lower_bound_fields=lower_fields,
            region_markers=[],
            build_mode="conformal_occ",
            fallbacks_triggered=[],
            mesh_options=MeshOptions(
                size_fields=upper_fields,
                lower_bound_fields=lower_fields,
            ),
        )

        self.assertEqual(report.authored_regions_count, 2)
        # The upper field alone cannot count the core policy as realized when
        # its scoped lower field was rejected; the lower-only region does count.
        self.assertEqual(report.realized_regions_count, 1)
        realized = report.to_dict()["size_fields_realized"]
        core_entries = [
            entry
            for entry in realized
            if entry["params"].get("RegionId") == "owner:core"
        ]
        self.assertEqual(
            {(entry["role"], entry["status"]) for entry in core_entries},
            {("upper_target", "applied"), ("lower_bound", "rejected")},
        )
        self.assertEqual(
            [
                entry["role"]
                for entry in realized
                if entry["params"].get("RegionId") == "owner:floor-only"
            ],
            ["lower_bound"],
        )

    def test_arch_waveguide_skyrmion_core_refinement_actual_mesh_density(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")
        # Create waveguide
        waveguide = fm.ArchWaveguide(
            length=180e-9,
            width=60e-9,
            height=40e-9,
            arch_height=0.0,
            name="waveguide",
        )

        # Region for skyrmion core refinement
        object_regions = [
            {
                "owner_object": "waveguide",
                "enabled": True,
                "shape": {
                    "kind": "cylinder",
                    "radius": 15e-9,
                    "height": 10e-9,
                    "center": [0.0, 0.0, 0.0],
                    "axis": [0.0, 0.0, 1.0],
                },
                "mesh_policy": {
                    "maximum_element_size": 3e-9,
                    "minimum_element_size": 1.5e-9,
                    "transition_distance": 5e-9,
                    "order": 1,
                },
            }
        ]

        per_object_recipes = {
            # Keep the enclosing body and region policies within their authored
            # [1.5, 3] nm interval for this original density benchmark.
            "waveguide": PerObjectMeshRecipe(hmax=20e-9, hmin=1.5e-9),
        }
        study_universe = {
            "mode": "manual",
            "size": [400e-9, 200e-9, 100e-9],
            "center": [0.0, 0.0, 0.0],
            "airbox_hmax": 50e-9,
            "airbox_hmin": 10e-9,
        }

        mesh_workflow = {
            "mesh_options": {
                "scene_problem_patch": {
                    "object_regions": object_regions
                }
            }
        }

        mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[waveguide],
            hints=fm.FEM(order=1, hmax=20e-9),
            study_universe=study_universe,
            per_object_recipes=per_object_recipes,
            mesh_workflow=mesh_workflow,
        )

        self.assertEqual(report.effective_per_object_targets["waveguide"].hmax, 20e-9)
        region_fields = [
            field for field in report.size_fields_realized
            if field["role"] == "upper_target"
            and field["source"] == "region_mesh_policy"
            and field["target"] == "waveguide"
        ]
        self.assertEqual(len(region_fields), 1, report.to_dict())
        self.assertEqual(region_fields[0]["kind"], "ComponentRestrictedGradedCylinder")
        self.assertEqual(region_fields[0]["status"], "applied")
        self.assertEqual(region_fields[0]["params"]["VIn"], 3e-9)
        region_lower_fields = [
            field
            for field in report.size_fields_realized
            if field["role"] == "lower_bound"
            and field["source"] == "region_mesh_policy"
            and field["target"] == "waveguide"
        ]
        self.assertEqual(len(region_lower_fields), 1, report.to_dict())
        self.assertEqual(region_lower_fields[0]["status"], "applied")
        self.assertEqual(region_lower_fields[0]["params"]["MinimumElementSize"], 1.5e-9)
        body_lower_fields = [
            field
            for field in report.size_fields_realized
            if field["role"] == "lower_bound"
            and field["source"] == "per_object_mesh_recipe"
            and field["target"] == "waveguide"
        ]
        self.assertEqual(len(body_lower_fields), 1, report.to_dict())
        self.assertEqual(body_lower_fields[0]["status"], "applied")
        self.assertEqual(body_lower_fields[0]["params"]["MinimumElementSize"], 1.5e-9)
        bulk_fields = [
            field for field in report.size_fields_realized
            if field["kind"] == "ComponentVolumeConstant" and field["target"] == "waveguide"
        ]
        self.assertEqual(len(bulk_fields), 1, report.to_dict())
        self.assertEqual(bulk_fields[0]["status"], "applied")
        self.assertEqual(bulk_fields[0]["params"]["VIn"], 20e-9)

        waveguide_marker = None
        for entry in region_markers:
            if entry.get("geometry_name") == "waveguide":
                waveguide_marker = entry.get("marker")
        self.assertIsNotNone(waveguide_marker)

        nodes = np.asarray(mesh.nodes, dtype=np.float64)
        elements = np.asarray(mesh.elements, dtype=np.int32)
        element_markers = np.asarray(mesh.element_markers, dtype=np.int32)
        region_edge_lengths, bulk_edge_lengths = _tet_edge_lengths_by_cylinder_scope(
            mesh,
            int(waveguide_marker),
            radius=15e-9,
            half_height=5e-9,
        )

        self.assertTrue(len(region_edge_lengths) > 0)
        self.assertTrue(len(bulk_edge_lengths) > 0)

        median_region = np.median(region_edge_lengths)
        median_bulk = np.median(bulk_edge_lengths)

        # Write failure evidence locally only when explicitly configured.
        try:
            self.assertLessEqual(median_region, 5e-9)
            self.assertGreaterEqual(median_bulk, 10e-9)
        except AssertionError as density_error:
            artifact_root = os.environ.get("FULLMAG_MESH_FAILURE_ARTIFACT_DIR")
            if artifact_root:
                try:
                    import importlib.metadata

                    _write_density_failure_capture(
                        Path(artifact_root) / "arch-waveguide-skyrmion-core-density",
                        test_id=self.id(),
                        nodes=nodes,
                        elements=elements,
                        element_markers=element_markers,
                        magnetic_marker=int(waveguide_marker),
                        cylinder_radius=15e-9,
                        cylinder_half_height=5e-9,
                        region_edge_lengths=region_edge_lengths,
                        bulk_edge_lengths=bulk_edge_lengths,
                        evidence_context={
                            "inputs": {
                                "geometry": {
                                    "kind": "arch_waveguide",
                                    "name": "waveguide",
                                    "length": 180e-9,
                                    "width": 60e-9,
                                    "height": 40e-9,
                                    "arch_height": 0.0,
                                },
                                "materials": [],
                                "hints": {"engine": "fem", "order": 1, "hmax": 20e-9},
                                "study_universe": study_universe,
                                "mesh_workflow": mesh_workflow,
                                "per_object_recipes": {
                                    name: recipe.to_ir()
                                    for name, recipe in per_object_recipes.items()
                                },
                                "resolved_gmsh_threads": _resolve_gmsh_thread_count(),
                            },
                            "dependencies": {
                                name: importlib.metadata.version(name)
                                for name in ("gmsh", "numpy", "scipy", "trimesh")
                            },
                            "report": report.to_dict(),
                            "region_markers": region_markers,
                            "thresholds": {
                                "region_median_max_m": 5e-9,
                                "bulk_median_min_m": 10e-9,
                            },
                        },
                    )
                except Exception as artifact_error:
                    density_error.add_note(f"could not preserve density failure artifacts: {artifact_error}")
            raise

    def test_density_failure_capture_writes_local_evidence_without_gmsh(self) -> None:
        nodes = np.asarray(
            [
                [0.0, 0.0, 0.0],
                [1e-9, 0.0, 0.0],
                [0.0, 1e-9, 0.0],
                [0.0, 0.0, 1e-9],
            ],
            dtype=np.float64,
        )
        elements = np.asarray([[0, 1, 2, 3]], dtype=np.int32)
        element_markers = np.asarray([1], dtype=np.int32)

        with tempfile.TemporaryDirectory() as tmp_dir:
            artifact_dir = Path(tmp_dir) / "density-failure"
            _write_density_failure_capture(
                artifact_dir,
                test_id="density-capture-regression",
                nodes=nodes,
                elements=elements,
                element_markers=element_markers,
                magnetic_marker=1,
                cylinder_radius=2e-9,
                cylinder_half_height=2e-9,
                region_edge_lengths=[1e-9, 2e-9],
                bulk_edge_lengths=[3e-9],
                evidence_context={
                    "report": {"build_mode": "conformal_occ"},
                    "thresholds": {"region_median_max_m": 5e-9},
                },
            )

            mesh_path = artifact_dir / "mesh-and-roi.npz"
            evidence_path = artifact_dir / "failure-evidence.json"
            self.assertTrue(mesh_path.is_file())
            self.assertTrue(evidence_path.is_file())
            evidence = json.loads(evidence_path.read_text(encoding="utf-8"))
            self.assertEqual(evidence["test"], "density-capture-regression")
            self.assertEqual(evidence["selection"]["roi_element_count"], 1)
            self.assertEqual(evidence["mesh_payload"]["element_count"], 1)
            self.assertEqual(evidence["report"]["build_mode"], "conformal_occ")

    def test_density_failure_capture_preserves_empty_roi(self) -> None:
        nodes = np.asarray(
            [
                [10e-9, 0.0, 0.0],
                [11e-9, 0.0, 0.0],
                [10e-9, 1e-9, 0.0],
                [10e-9, 0.0, 1e-9],
            ],
            dtype=np.float64,
        )
        elements = np.asarray([[0, 1, 2, 3]], dtype=np.int32)
        element_markers = np.asarray([1], dtype=np.int32)

        with tempfile.TemporaryDirectory() as tmp_dir:
            artifact_dir = Path(tmp_dir) / "empty-density-roi"
            _write_density_failure_capture(
                artifact_dir,
                test_id="empty-density-roi-regression",
                nodes=nodes,
                elements=elements,
                element_markers=element_markers,
                magnetic_marker=1,
                cylinder_radius=2e-9,
                cylinder_half_height=2e-9,
                region_edge_lengths=[],
                bulk_edge_lengths=[1e-9] * 6,
                evidence_context={"inputs": {"fixture": "finite-tetrahedron-outside-roi"}},
                sample_membership="edge_midpoint",
            )

            mesh_path = artifact_dir / "mesh-and-roi.npz"
            evidence_path = artifact_dir / "failure-evidence.json"
            evidence_text = evidence_path.read_text(encoding="utf-8")
            evidence = json.loads(evidence_text)
            self.assertEqual(
                evidence["schema_version"], "fullmag.meshing.density_failure.v1"
            )
            self.assertEqual(evidence["units"], {"coordinates": "m", "edge_lengths": "m"})
            self.assertNotIn("NaN", evidence_text)
            self.assertEqual(
                evidence["selection"]["membership"],
                "magnetic marker and finite-cylinder edge midpoint",
            )
            self.assertEqual(evidence["selection"]["roi_edge_midpoint_count"], 0)
            self.assertEqual(
                evidence["edge_midpoint_coverage"][
                    "edge_midpoints_within_finite_cylinder_count"
                ],
                0,
            )
            self.assertEqual(
                evidence["region_edge_statistics"],
                {
                    "count": 0,
                    "finite_count": 0,
                    "min_m": None,
                    "p05_m": None,
                    "median_m": None,
                    "p95_m": None,
                    "max_m": None,
                },
            )
            self.assertTrue(mesh_path.is_file())
            with np.load(mesh_path) as mesh_data:
                np.testing.assert_array_equal(mesh_data["nodes_m"], nodes)
                np.testing.assert_array_equal(mesh_data["elements"], elements)
                np.testing.assert_array_equal(
                    mesh_data["element_markers"], element_markers
                )
                np.testing.assert_array_equal(
                    mesh_data["edge_node_indices"],
                    np.asarray([[[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]]]),
                )
                self.assertEqual(mesh_data["edge_lengths_m"].shape, (1, 6))
                self.assertTrue(np.all(np.isfinite(mesh_data["edge_lengths_m"])))
                self.assertTrue(np.all(mesh_data["edge_lengths_m"] > 0.0))
                self.assertEqual(mesh_data["region_edge_lengths_m"].shape, (0,))
                self.assertEqual(
                    mesh_data["selected_roi_edge_midpoint_indices"].shape, (0, 2)
                )

    def test_swept_source_face_lower_bounds_compose_before_generation(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        def source_plane_edges(mesh: MeshData, z: float, selector) -> list[float]:
            nodes = np.asarray(mesh.nodes, dtype=np.float64)
            offsets = np.asarray(mesh.cell_offsets, dtype=np.int64)
            cell_nodes = np.asarray(mesh.cell_nodes, dtype=np.int32)
            seen: set[tuple[int, int]] = set()
            lengths: list[float] = []
            for cell_index in range(mesh.n_elements):
                cell = cell_nodes[offsets[cell_index] : offsets[cell_index + 1]]
                plane_nodes = [
                    int(node)
                    for node in cell
                    if abs(float(nodes[int(node), 2]) - z) <= 1e-15
                ]
                for first_index in range(len(plane_nodes)):
                    for second_index in range(first_index + 1, len(plane_nodes)):
                        first, second = plane_nodes[first_index], plane_nodes[second_index]
                        edge = (min(first, second), max(first, second))
                        if edge in seen:
                            continue
                        midpoint = 0.5 * (nodes[first] + nodes[second])
                        if selector(midpoint):
                            seen.add(edge)
                            lengths.append(
                                float(np.linalg.norm(nodes[first] - nodes[second]))
                            )
            return lengths

        ring = fm.Difference(
            base=fm.Box(40e-9, 40e-9, 10e-9, name="floor_ring_box"),
            tool=fm.Cylinder(radius=8e-9, height=10e-9, name="floor_ring_hole"),
            name="floor_ring",
        )
        ring_floor = {
            "kind": "ComponentVolumeLowerBound",
            "params": {
                "GeometryName": ring.geometry_name,
                "MinimumElementSize": 8e-9,
                "Source": "per_geometry_mesh_policy",
            },
        }
        with patch.object(
            gmsh_swept,
            "_apply_mixed_source_face_mesh_options",
            wraps=gmsh_swept._apply_mixed_source_face_mesh_options,
        ) as ring_source_face:
            ring_mesh = gmsh_swept.generate_swept_box_cylinder_ring_mesh(
                ring,
                10e-9,
                3,
                order=1,
                distribution="fixed",
                recombine=False,
                airbox=None,
                options=MeshOptions(
                    size_fields=[
                        {
                            "kind": "Box",
                            "params": {
                                "VIn": 2e-9,
                                "VOut": 10e-9,
                                "XMin": -22e-9,
                                "XMax": 22e-9,
                                "YMin": -22e-9,
                                "YMax": 22e-9,
                                "ZMin": -6e-9,
                                "ZMax": 6e-9,
                            },
                        }
                    ],
                    lower_bound_fields=[ring_floor],
                    compute_quality=False,
                    per_element_quality=False,
                ),
            )
        ring_source_face.assert_called_once()
        ring_edges = source_plane_edges(
            ring_mesh, -5e-9, lambda _point: True
        )
        self.assertTrue(ring_edges)
        ring_median = float(np.median(ring_edges))
        # The owner floor is the only owner-tagged field; the generic 2 nm
        # refinement composes as max(8 nm floor, min(10 nm base, 2 nm target)).
        # This checks a characteristic size, not a strict edge floor.
        self.assertGreater(ring_median, 4e-9)
        self.assertLess(ring_median, 16e-9)

        owner_name = "mixed_source_face_owner"
        component_bulk = {
            "kind": "ComponentVolumeConstant",
            "params": {"GeometryName": owner_name, "VIn": 20e-9, "VOut": 20e-9},
        }
        interface_refinement = {
            "kind": "ComponentRestrictedBox",
            "params": {
                "GeometryName": owner_name,
                "VIn": 2e-9,
                "VOut": 20e-9,
                "XMin": -18e-9,
                "XMax": 18e-9,
                "YMin": -13e-9,
                "YMax": 13e-9,
                "ZMin": -10e-9,
                "ZMax": 6e-9,
            },
        }
        local_floor = {
            "kind": "ComponentRegionLowerBound",
            "params": {
                "GeometryName": owner_name,
                "RegionId": f"{owner_name}:source-floor",
                "ShapeKind": "box",
                "Center": [0.0, 0.0, -2e-9],
                "Size": [36e-9, 26e-9, 16e-9],
                "MinimumElementSize": 8e-9,
                "Source": "region_mesh_policy",
            },
        }

        def mixed_box_mesh(*, include_floor: bool) -> MeshData:
            options = MeshOptions(
                mesh_strategy="swept_prism",
                size_fields=[dict(component_bulk), dict(interface_refinement)],
                lower_bound_fields=[dict(local_floor)] if include_floor else [],
                compute_quality=False,
                per_element_quality=False,
            )
            with patch.object(
                gmsh_swept,
                "_apply_mixed_source_face_mesh_options",
                wraps=gmsh_swept._apply_mixed_source_face_mesh_options,
            ) as source_face:
                mesh = gmsh_swept.generate_swept_box_mesh(
                    (80e-9, 60e-9, 16e-9),
                    20e-9,
                    2,
                    thin_axis=2,
                    order=1,
                    distribution="fixed",
                    element_ratio=1.0,
                    symmetric=False,
                    recombine=False,
                    airbox=AirboxOptions(
                        size=(160e-9, 120e-9, 100e-9),
                        center=(0.0, 0.0, 0.0),
                        maximum_element_size=30e-9,
                    ),
                    options=options,
                    geometry_name=owner_name,
                )
            source_face.assert_called_once()
            self.assertEqual(
                source_face.call_args.kwargs["opts"].lower_bound_fields,
                options.lower_bound_fields,
            )
            return mesh

        baseline = mixed_box_mesh(include_floor=False)
        floored = mixed_box_mesh(include_floor=True)

        def in_region(point: np.ndarray) -> bool:
            return abs(float(point[0])) <= 16e-9 and abs(float(point[1])) <= 11e-9

        def outside_region(point: np.ndarray) -> bool:
            return abs(float(point[0])) >= 25e-9 or abs(float(point[1])) >= 20e-9

        baseline_core = source_plane_edges(baseline, -8e-9, in_region)
        floored_core = source_plane_edges(floored, -8e-9, in_region)
        floored_bulk = source_plane_edges(floored, -8e-9, outside_region)
        self.assertTrue(baseline_core)
        self.assertTrue(floored_core)
        self.assertTrue(floored_bulk)
        baseline_median = float(np.median(baseline_core))
        core_median = float(np.median(floored_core))
        bulk_median = float(np.median(floored_bulk))
        # Inside the interface field, max(8 nm floor, min(20 nm base, 2 nm
        # refinement)) sets an 8 nm target. The rest of the owner stays coarser.
        self.assertGreater(core_median, baseline_median * 1.5)
        self.assertGreater(core_median, 4e-9)
        self.assertLess(core_median, 16e-9)
        self.assertGreater(bulk_median, core_median)

    def test_source_plane_seed_rejects_invalid_surface_bounding_box(self) -> None:
        options = MeshOptions(
            size_fields=[
                {
                    "kind": "ComponentRestrictedBox",
                    "params": {
                        "GeometryName": "source-owner",
                        "VIn": 2e-9,
                        "VOut": 20e-9,
                        "XMin": -18e-9,
                        "XMax": 18e-9,
                        "YMin": -13e-9,
                        "YMax": 13e-9,
                        "ZMin": -10e-9,
                        "ZMax": 6e-9,
                    },
                }
            ]
        )
        invalid_boxes = (
            object(),
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0, 1.0, float("nan")],
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        )
        for invalid_bbox in invalid_boxes:
            with self.subTest(invalid_bbox=repr(invalid_bbox)):
                fake_gmsh = SimpleNamespace(
                    model=SimpleNamespace(
                        getBoundingBox=lambda _dim, _tag, value=invalid_bbox: value
                    )
                )
                with self.assertRaisesRegex(
                    RuntimeError, "source-surface bounding-box"
                ):
                    gmsh_swept._embed_mixed_source_face_seed_points(
                        fake_gmsh,
                        source_surface=7,
                        opts=options,
                        hscale=1.0e6,
                        source_geometry_name="source-owner",
                    )

    def test_source_plane_seed_supports_graded_component_fields(self) -> None:
        class _SourceFaceGmsh:
            def __init__(self) -> None:
                self.field = _RecordingFieldApi()
                self.field.list = lambda: list(self.field.kinds)  # type: ignore[attr-defined]
                self.points: list[tuple[float, float, float, float]] = []
                self.embeds: list[tuple[int, list[int], int, int]] = []
                self.inside_calls: list[tuple[int, int, list[float]]] = []
                self.option = SimpleNamespace(setNumber=lambda _name, _value: None)
                self.model = SimpleNamespace(
                    mesh=SimpleNamespace(
                        field=self.field,
                        embed=self._embed,
                    ),
                    geo=SimpleNamespace(
                        addPoint=self._add_point,
                        synchronize=lambda: None,
                    ),
                    getBoundingBox=lambda _dim, _tag: (
                        -4.0, -3.0, 0.0, 4.0, 3.0, 0.0
                    ),
                    isInside=self._is_inside,
                )

            def _add_point(
                self, x: float, y: float, z: float, mesh_size: float
            ) -> int:
                self.points.append((x, y, z, mesh_size))
                return len(self.points)

            def _embed(
                self, dimension: int, tags: list[int], target_dimension: int, target: int
            ) -> None:
                self.embeds.append((dimension, list(tags), target_dimension, target))

            def _is_inside(
                self, dimension: int, tag: int, point: list[float]
            ) -> int:
                self.inside_calls.append((dimension, tag, list(point)))
                # Simulate the circular CSG hole in the source face.
                return int(np.hypot(point[0], point[1]) >= 0.5)

        graded_box = {
            "kind": "ComponentRestrictedGradedBox",
            "params": {
                "GeometryName": "source-owner",
                "VIn": 1.0,
                "VOut": 8.0,
                "TransitionDistance": 2.0,
                "Size": [4.0, 4.0, 4.0],
                "Center": [0.0, 0.0, 0.0],
            },
        }
        graded_cylinder = {
            "kind": "ComponentRestrictedGradedCylinder",
            "params": {
                "GeometryName": "source-owner",
                "VIn": 1.0,
                "VOut": 8.0,
                "TransitionDistance": 2.0,
                "Radius": 1.0,
                "Height": 4.0,
                "Center": [0.0, 0.0, 0.0],
                "Axis": [0.0, 0.0, 1.0],
            },
        }
        options = MeshOptions(size_fields=[graded_box, graded_cylinder])
        gmsh = _SourceFaceGmsh()
        with patch.object(gmsh_swept, "_apply_mesh_options") as apply_mesh_options:
            restricted = gmsh_swept._apply_mixed_source_face_mesh_options(
                gmsh,
                source_surface=7,
                hmax_scaled=8.0,
                order=1,
                opts=options,
                hscale=1.0,
                source_geometry_name="source-owner",
            )

        apply_mesh_options.assert_called_once()
        self.assertIsInstance(restricted, int)
        self.assertTrue(gmsh.embeds)
        self.assertTrue(gmsh.inside_calls)
        self.assertTrue(
            all(np.hypot(point[0], point[1]) >= 0.5 for point in gmsh.points)
        )
        self.assertEqual(
            gmsh_swept._localize_source_plane_seed_descriptor(
                graded_box, normal_axis=2, face_axes=[0, 1]
            )["params"]["TransitionDistance"],
            2.0,
        )
        default_axis_cylinder = {
            "kind": graded_cylinder["kind"],
            "params": {
                key: value
                for key, value in graded_cylinder["params"].items()
                if key != "Axis"
            },
        }
        self.assertEqual(
            gmsh_swept._localize_source_plane_seed_descriptor(
                default_axis_cylinder, normal_axis=2, face_axes=[0, 1]
            )["params"]["Axis"],
            [0.0, 0.0, 1.0],
        )

        non_projectable_cylinder = {
            "kind": "ComponentRestrictedGradedCylinder",
            "params": {
                **graded_cylinder["params"],
                "Axis": [1.0, 0.0, 0.0],
            },
        }
        bad_options = MeshOptions(size_fields=[non_projectable_cylinder])
        with self.assertRaisesRegex(ValueError, "axis parallel to the source-face normal"):
            gmsh_swept._apply_mixed_source_face_mesh_options(
                _SourceFaceGmsh(),
                source_surface=7,
                hmax_scaled=8.0,
                order=1,
                opts=bad_options,
                hscale=1.0,
                source_geometry_name="source-owner",
            )

    def test_ring_chordal_bound_guard_and_refinement(self) -> None:
        quarter_circle_gaps = np.full(4, 0.5 * np.pi, dtype=np.float64)
        square_ring_cap_area = _polygonal_ring_annular_cap_area(
            radius_m=1.0,
            angular_gaps_rad=quarter_circle_gaps,
            outer_width_m=4.0,
            outer_height_m=4.0,
        )
        self.assertAlmostEqual(square_ring_cap_area, 14.0, delta=64.0 * np.finfo(float).eps)
        self.assertGreater(square_ring_cap_area, 0.0)

        radius = 8e-9
        thickness = 10e-9
        tolerance = 64.0 * np.finfo(float).eps * 20e-9
        planes = [-0.5 * thickness, 0.5 * thickness]

        def ring_wall(segment_count: int) -> tuple[np.ndarray, np.ndarray]:
            angles = 2.0 * np.pi * np.arange(segment_count) / segment_count
            ring_xy = np.column_stack((radius * np.cos(angles), radius * np.sin(angles)))
            nodes = np.vstack(
                (
                    np.column_stack((ring_xy, np.full(segment_count, planes[0]))),
                    np.column_stack((ring_xy, np.full(segment_count, planes[1]))),
                )
            )
            faces: list[list[int]] = []
            for index in range(segment_count):
                following = (index + 1) % segment_count
                lower_a, lower_b = index, following
                upper_a, upper_b = segment_count + index, segment_count + following
                faces.extend(
                    ([lower_a, lower_b, upper_b], [lower_a, upper_b, upper_a])
                )
            return nodes, np.asarray(faces, dtype=np.int32)

        coarse_nodes, coarse_faces = ring_wall(8)
        coarse_defect, coarse_bound, _ = _verified_ring_prism_chordal_volume_bound(
            coarse_nodes,
            coarse_faces,
            radius_m=radius,
            z_planes_m=planes,
            coordinate_tolerance_m=tolerance,
        )
        fine_nodes, fine_faces = ring_wall(16)
        fine_defect, fine_bound, _ = _verified_ring_prism_chordal_volume_bound(
            fine_nodes,
            fine_faces,
            radius_m=radius,
            z_planes_m=planes,
            coordinate_tolerance_m=tolerance,
        )
        self.assertGreater(coarse_defect, 0.0)
        self.assertLessEqual(coarse_defect, coarse_bound)
        self.assertLess(fine_defect, coarse_defect)
        self.assertLess(fine_bound, coarse_bound)
        self.assertLessEqual(fine_defect, fine_bound)

        wrong_radius = np.array(coarse_nodes, copy=True)
        wrong_radius[0, 0] *= 1.1
        with self.assertRaisesRegex(AssertionError, "authored radius"):
            _verified_ring_prism_chordal_volume_bound(
                wrong_radius,
                coarse_faces,
                radius_m=radius,
                z_planes_m=planes,
                coordinate_tolerance_m=tolerance,
            )
        with self.assertRaisesRegex(AssertionError, "exactly one cap"):
            _classify_ring_body_boundary_face(
                np.asarray(
                    [
                        [-20e-9, -1e-9, -5e-9],
                        [-20e-9, 0.0, -5e-9],
                        [-20e-9, 1e-9, -5e-9],
                    ]
                ),
                radius_m=8e-9,
                z_bounds_m=(-5e-9, 5e-9),
                xy_bounds_m=(-20e-9, 20e-9),
                coordinate_tolerance_m=tolerance,
            )
        with self.assertRaisesRegex(AssertionError, "exactly one cap"):
            _classify_ring_body_boundary_face(
                np.asarray(
                    [
                        [0.0, 0.0, 0.0],
                        [2e-9, 0.0, 1e-9],
                        [0.0, 2e-9, 2e-9],
                    ]
                ),
                radius_m=8e-9,
                z_bounds_m=(-5e-9, 5e-9),
                xy_bounds_m=(-20e-9, 20e-9),
                coordinate_tolerance_m=tolerance,
            )
        tetrahedron_surface = np.asarray(
            [[0, 1, 2], [0, 1, 3], [0, 2, 3], [1, 2, 3]],
            dtype=np.int32,
        )
        _verify_closed_triangle_surface(tetrahedron_surface)
        with self.assertRaisesRegex(AssertionError, "two incident facets"):
            _verify_closed_triangle_surface(tetrahedron_surface[:-1])

        square_nodes = np.asarray(
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]]
        )
        square_faces = np.asarray([[0, 1, 2], [0, 2, 3]], dtype=np.int32)
        square_boundary = {(0, 1), (1, 2), (2, 3), (0, 3)}
        _verified_planar_patch_area(
            square_nodes,
            square_faces,
            fixed_axis=2,
            fixed_value=0.0,
            axes=(0, 1),
            bounds=(0.0, 1.0, 0.0, 1.0),
            expected_boundary_edges=square_boundary,
            expected_area_m2=1.0,
            area_tolerance_m2=1e-12,
            coordinate_tolerance_m=1e-12,
        )
        with self.assertRaisesRegex(AssertionError, "incomplete boundary"):
            _verified_planar_patch_area(
                square_nodes,
                square_faces[:1],
                fixed_axis=2,
                fixed_value=0.0,
                axes=(0, 1),
                bounds=(0.0, 1.0, 0.0, 1.0),
                expected_boundary_edges=square_boundary,
                expected_area_m2=1.0,
                area_tolerance_m2=1e-12,
                coordinate_tolerance_m=1e-12,
            )

        with self.assertRaisesRegex(AssertionError, "incomplete plane vertex set"):
            _verified_ring_prism_chordal_volume_bound(
                coarse_nodes,
                coarse_faces,
                radius_m=radius,
                z_planes_m=[planes[0], 0.0, planes[1]],
                coordinate_tolerance_m=tolerance,
            )
        missing_half_wall = coarse_faces[:-1]
        with self.assertRaisesRegex(AssertionError, "exactly two triangles"):
            _verified_ring_prism_chordal_volume_bound(
                coarse_nodes,
                missing_half_wall,
                radius_m=radius,
                z_planes_m=planes,
                coordinate_tolerance_m=tolerance,
            )
        duplicate_half_wall = np.array(coarse_faces, copy=True)
        duplicate_half_wall[1] = duplicate_half_wall[0]
        with self.assertRaisesRegex(AssertionError, "duplicate triangle"):
            _verified_ring_prism_chordal_volume_bound(
                coarse_nodes,
                duplicate_half_wall,
                radius_m=radius,
                z_planes_m=planes,
                coordinate_tolerance_m=tolerance,
            )
        noncomplementary_split = np.array(coarse_faces, copy=True)
        noncomplementary_split[1] = [0, 1, len(coarse_nodes) // 2]
        with self.assertRaisesRegex(AssertionError, "complementary halves"):
            _verified_ring_prism_chordal_volume_bound(
                coarse_nodes,
                noncomplementary_split,
                radius_m=radius,
                z_planes_m=planes,
                coordinate_tolerance_m=tolerance,
            )
        incomplete_wall = coarse_faces[2:]
        with self.assertRaisesRegex(AssertionError, "missing a polygon side"):
            _verified_ring_prism_chordal_volume_bound(
                coarse_nodes,
                incomplete_wall,
                radius_m=radius,
                z_planes_m=planes,
                coordinate_tolerance_m=tolerance,
            )
        off_plane_wall = np.array(coarse_nodes, copy=True)
        off_plane_wall[0, 2] = 0.25 * thickness
        with self.assertRaisesRegex(AssertionError, "between exact layer planes"):
            _verified_ring_prism_chordal_volume_bound(
                off_plane_wall,
                coarse_faces,
                radius_m=radius,
                z_planes_m=planes,
                coordinate_tolerance_m=tolerance,
            )

    def test_scoped_exact_ring_lower_bound_uses_layer_route_and_report(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        geometry = fm.Difference(
            base=fm.Box(40e-9, 40e-9, 10e-9, name="scoped_ring_box"),
            tool=fm.Cylinder(radius=8e-9, height=10e-9, name="scoped_ring_hole"),
            name="scoped_ring",
        )
        mesh_workflow = {
            "mesh_options": {
                "mesh_strategy": "thin_film_tetrahedral",
                "through_thickness_elements": 3,
                "periodic_pair_ids": ["x_faces", "y_faces"],
                "size_fields": [
                    {
                        "kind": "ComponentVolumeConstant",
                        "params": {
                            "GeometryName": geometry.geometry_name,
                            "VIn": 10e-9,
                            "VOut": 20e-9,
                        },
                    },
                    {
                        "kind": "Box",
                        "params": {
                            "VIn": 2e-9,
                            "VOut": 20e-9,
                            "XMin": -18e-9,
                            "XMax": 18e-9,
                            "YMin": -18e-9,
                            "YMax": 18e-9,
                            "ZMin": -18e-9,
                            "ZMax": 18e-9,
                        },
                    },
                ],
            },
            "per_geometry": [
                {
                    "geometry": geometry.geometry_name,
                    "minimum_element_size": 8e-9,
                }
            ],
        }
        study_universe = {
            "mode": "manual",
            "size": [40e-9, 40e-9, 410e-9],
            "center": [0.0, 0.0, 0.0],
            "airbox_hmax": 20e-9,
            "airbox_hmin": 2e-9,
        }
        with patch.object(
            gmsh_swept,
            "_apply_mixed_source_face_mesh_options",
            wraps=gmsh_swept._apply_mixed_source_face_mesh_options,
        ) as source_face:
            mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[geometry],
                hints=fm.FEM(order=1, hmax=10e-9),
                study_universe=study_universe,
                mesh_workflow=mesh_workflow,
            )
        # The exact-cell route's starting face belongs to the airbox, so the
        # owner floor is applied after per-layer volumes exist, never projected
        # onto air merely to change a shared source triangulation.
        source_face.assert_not_called()
        self.assertEqual(report.build_mode, "single_geometry_geo_ring")
        thin_film = next(
            status
            for status in report.operation_statuses
            if status.kind == "thin_film" and status.scope == geometry.geometry_name
        )
        self.assertEqual(thin_film.status, "applied")
        self.assertEqual(thin_film.actual_method, "geo_layer_partitioned_tetrahedral")
        self.assertTrue(thin_film.details["layer_planes_realized"])
        self.assertEqual(thin_film.details["layer_plane_verification"], "verified")
        self.assertEqual(thin_film.details["resolved_layer_partitions"], 3)
        floor_records = [
            entry
            for entry in report.to_dict()["size_fields_realized"]
            if entry["role"] == "lower_bound"
            and entry["source"] == "per_geometry_mesh_policy"
            and entry["target"] == geometry.geometry_name
        ]
        self.assertEqual(len(floor_records), 1, report.to_dict())
        self.assertEqual(floor_records[0]["status"], "applied")

        nodes = np.asarray(mesh.nodes, dtype=np.float64)
        cells = np.asarray(mesh.elements, dtype=np.int32)
        markers = np.asarray(mesh.element_markers, dtype=np.int32)
        self.assertEqual(set(mesh.cell_types.tolist()), {"tet4"})
        xyz = nodes[cells]
        volumes = np.linalg.det(xyz[:, 1:] - xyz[:, :1]) / 6.0
        self.assertTrue(np.all(np.isfinite(volumes)))
        self.assertTrue(np.all(volumes > 0.0))
        body_marker = next(
            int(entry["marker"])
            for entry in region_markers
            if entry.get("geometry_name") == geometry.geometry_name
        )
        body_mask = markers == body_marker
        body_nodes = np.unique(cells[body_mask].reshape(-1))
        for plane in np.linspace(-5e-9, 5e-9, 4):
            self.assertTrue(np.any(np.abs(nodes[body_nodes, 2] - plane) <= 1e-15))
        self.assertAlmostEqual(
            float(volumes.sum()),
            40e-9 * 40e-9 * 410e-9,
            delta=1e-12 * 40e-9 * 40e-9 * 410e-9,
        )
        coordinate_scale = max(float(np.max(np.abs(nodes))), 8e-9)
        coordinate_tolerance = 64.0 * np.finfo(float).eps * coordinate_scale
        body_planes = np.linspace(-5e-9, 5e-9, 4, dtype=np.float64)
        body_coordinates = nodes[body_nodes]
        np.testing.assert_allclose(
            [
                np.min(body_coordinates[:, 0]),
                np.min(body_coordinates[:, 1]),
                np.min(body_coordinates[:, 2]),
                np.max(body_coordinates[:, 0]),
                np.max(body_coordinates[:, 1]),
                np.max(body_coordinates[:, 2]),
            ],
            [-20e-9, -20e-9, -5e-9, 20e-9, 20e-9, 5e-9],
            rtol=0.0,
            atol=coordinate_tolerance,
        )
        all_boundary_faces = np.asarray(mesh.boundary_faces, dtype=np.int32)
        self.assertEqual(mesh.facet_roles.shape, (len(all_boundary_faces),))
        global_boundary_ordinals: dict[tuple[int, int, int], int] = {}
        for ordinal, face in enumerate(all_boundary_faces):
            key = tuple(sorted(int(node) for node in face))
            self.assertNotIn(key, global_boundary_ordinals, "duplicate global boundary facet")
            global_boundary_ordinals[key] = ordinal

        local_tet_faces = ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))
        body_face_incidence: dict[tuple[int, int, int], int] = {}
        for tetrahedron in cells[body_mask]:
            for local_face in local_tet_faces:
                key = tuple(sorted(int(tetrahedron[index]) for index in local_face))
                body_face_incidence[key] = body_face_incidence.get(key, 0) + 1
        self.assertTrue(
            all(incidence in {1, 2} for incidence in body_face_incidence.values()),
            "body tetrahedra contain a nonmanifold face",
        )
        for plane in body_planes[1:-1]:
            seam_faces = [
                incidence
                for face, incidence in body_face_incidence.items()
                if all(abs(nodes[node, 2] - plane) <= coordinate_tolerance for node in face)
            ]
            self.assertTrue(seam_faces, f"body partition plane z={plane:.17g} m has no seam faces")
            self.assertTrue(
                all(incidence == 2 for incidence in seam_faces),
                f"body partition plane z={plane:.17g} m has an open or duplicated seam",
            )
        body_boundary_keys = sorted(
            key for key, incidence in body_face_incidence.items() if incidence == 1
        )
        self.assertTrue(body_boundary_keys, report.to_dict())
        self.assertTrue(
            set(body_boundary_keys).issubset(global_boundary_ordinals),
            "a body boundary facet is missing from the emitted boundary mesh",
        )
        global_interface_keys = {
            key
            for key, ordinal in global_boundary_ordinals.items()
            if str(mesh.facet_roles[ordinal]) == "material_interface"
        }
        self.assertTrue(global_interface_keys, report.to_dict())
        self.assertTrue(
            global_interface_keys.issubset(set(body_boundary_keys)),
            "an emitted material-interface facet is not part of the body boundary",
        )
        body_boundary_faces = np.asarray(body_boundary_keys, dtype=np.int32)
        _verify_closed_triangle_surface(body_boundary_faces)

        category_faces: dict[str, list[tuple[int, int, int]]] = {
            "cap_lower": [],
            "cap_upper": [],
            "outer_x_min": [],
            "outer_x_max": [],
            "outer_y_min": [],
            "outer_y_max": [],
            "hole_wall": [],
        }
        for face in body_boundary_faces:
            category = _classify_ring_body_boundary_face(
                nodes[face],
                radius_m=8e-9,
                z_bounds_m=(-5e-9, 5e-9),
                xy_bounds_m=(-20e-9, 20e-9),
                coordinate_tolerance_m=coordinate_tolerance,
            )
            category_faces[category].append(tuple(int(node) for node in face))
        for category in category_faces:
            self.assertTrue(
                category_faces[category],
                f"missing body boundary category {category}",
            )
        wall_faces = np.asarray(category_faces["hole_wall"], dtype=np.int32)
        self.assertGreater(len(wall_faces), 0, report.to_dict())

        for category, cap_z in (("cap_lower", -5e-9), ("cap_upper", 5e-9)):
            cap_faces = np.asarray(category_faces[category], dtype=np.int32)
            cap_node_ids = np.unique(cap_faces.reshape(-1))
            cap_radii = np.hypot(nodes[cap_node_ids, 0], nodes[cap_node_ids, 1])
            hole_node_ids = cap_node_ids[
                np.abs(cap_radii - 8e-9) <= coordinate_tolerance
            ]
            self.assertGreaterEqual(len(hole_node_ids), 3, category)
            angles = np.mod(
                np.arctan2(nodes[hole_node_ids, 1], nodes[hole_node_ids, 0]),
                2.0 * np.pi,
            )
            order = np.argsort(angles, kind="stable")
            hole_node_ids = hole_node_ids[order]
            angles = angles[order]
            gaps = np.diff(np.concatenate((angles, [angles[0] + 2.0 * np.pi])))
            self.assertTrue(np.all(gaps > 0.0), f"duplicate hole vertex on {category}")
            self.assertLessEqual(float(np.max(gaps)), np.pi + coordinate_tolerance / 8e-9)
            all_wall_nodes = np.unique(wall_faces.reshape(-1))
            wall_plane_nodes = all_wall_nodes[
                np.abs(nodes[all_wall_nodes, 2] - cap_z) <= coordinate_tolerance
            ]
            self.assertEqual(
                set(map(int, hole_node_ids)),
                set(map(int, wall_plane_nodes)),
                f"{category} and cylindrical wall do not share the complete polygon ring",
            )
            hole_boundary_edges = {
                tuple(
                    sorted(
                        (
                            int(hole_node_ids[index]),
                            int(hole_node_ids[(index + 1) % len(hole_node_ids)]),
                        )
                    )
                )
                for index in range(len(hole_node_ids))
            }
            outer_boundary_edges = _rectangle_patch_boundary_edges(
                nodes,
                cap_faces,
                axes=(0, 1),
                bounds=(-20e-9, 20e-9, -20e-9, 20e-9),
                coordinate_tolerance_m=coordinate_tolerance,
            )
            expected_area = _polygonal_ring_annular_cap_area(
                radius_m=8e-9,
                angular_gaps_rad=gaps,
                outer_width_m=40e-9,
                outer_height_m=40e-9,
            )
            perimeter = 4.0 * 40e-9 + sum(
                float(np.linalg.norm(nodes[first] - nodes[second]))
                for first, second in hole_boundary_edges
            )
            area_tolerance = (
                2.0 * perimeter * coordinate_tolerance
                + 64.0
                * np.finfo(float).eps
                * expected_area
                * len(cap_faces)
            )
            _verified_planar_patch_area(
                nodes,
                cap_faces,
                fixed_axis=2,
                fixed_value=cap_z,
                axes=(0, 1),
                bounds=(-20e-9, 20e-9, -20e-9, 20e-9),
                expected_boundary_edges=outer_boundary_edges | hole_boundary_edges,
                expected_area_m2=expected_area,
                area_tolerance_m2=area_tolerance,
                coordinate_tolerance_m=coordinate_tolerance,
            )

        outer_side_specs = (
            ("outer_x_min", 0, -20e-9, (1, 2)),
            ("outer_x_max", 0, 20e-9, (1, 2)),
            ("outer_y_min", 1, -20e-9, (0, 2)),
            ("outer_y_max", 1, 20e-9, (0, 2)),
        )
        for category, fixed_axis, fixed_value, axes in outer_side_specs:
            side_faces = np.asarray(category_faces[category], dtype=np.int32)
            side_boundary = _rectangle_patch_boundary_edges(
                nodes,
                side_faces,
                axes=axes,
                bounds=(-20e-9, 20e-9, -5e-9, 5e-9),
                coordinate_tolerance_m=coordinate_tolerance,
            )
            expected_area = 40e-9 * 10e-9
            perimeter = 2.0 * (40e-9 + 10e-9)
            area_tolerance = (
                2.0 * perimeter * coordinate_tolerance
                + 64.0
                * np.finfo(float).eps
                * expected_area
                * len(side_faces)
            )
            _verified_planar_patch_area(
                nodes,
                side_faces,
                fixed_axis=fixed_axis,
                fixed_value=fixed_value,
                axes=axes,
                bounds=(-20e-9, 20e-9, -5e-9, 5e-9),
                expected_boundary_edges=side_boundary,
                expected_area_m2=expected_area,
                area_tolerance_m2=area_tolerance,
                coordinate_tolerance_m=coordinate_tolerance,
            )
        chordal_defect_volume, chordal_volume_bound, maximum_angle_gap = (
            _verified_ring_prism_chordal_volume_bound(
                nodes,
                wall_faces,
                radius_m=8e-9,
                z_planes_m=body_planes.tolist(),
                coordinate_tolerance_m=coordinate_tolerance,
            )
        )
        self.assertGreater(maximum_angle_gap, 0.0)
        exact_body_volume = (40e-9 * 40e-9 - np.pi * (8e-9) ** 2) * 10e-9
        body_volume = float(volumes[body_mask].sum())
        body_volume_excess = body_volume - exact_body_volume
        volume_roundoff = 1e-12 * 40e-9 * 40e-9 * 10e-9
        self.assertGreaterEqual(body_volume_excess, -volume_roundoff)
        self.assertLessEqual(
            body_volume_excess,
            chordal_volume_bound + volume_roundoff,
        )
        self.assertAlmostEqual(
            body_volume_excess,
            chordal_defect_volume,
            delta=volume_roundoff,
        )

        def median_tet_edge_length(mask: np.ndarray) -> float:
            lengths: list[float] = []
            for tet in cells[mask]:
                for first_index in range(4):
                    for second_index in range(first_index + 1, 4):
                        lengths.append(
                            float(
                                np.linalg.norm(
                                    nodes[int(tet[first_index])]
                                    - nodes[int(tet[second_index])]
                                )
                            )
                        )
            return float(np.median(lengths))

        roi_cells = (
            (np.abs(np.mean(xyz[:, :, 0], axis=1)) <= 16e-9)
            & (np.abs(np.mean(xyz[:, :, 1], axis=1)) <= 16e-9)
            & (np.abs(np.mean(xyz[:, :, 2], axis=1)) <= 18e-9)
        )
        body_median = median_tet_edge_length(body_mask & roi_cells)
        air_median = median_tet_edge_length((~body_mask) & roi_cells)
        # The body floor is 8 nm over a 2 nm interface target; the air retains
        # its independent 2 nm target in the same spatial region.
        self.assertGreater(body_median, 4e-9)
        self.assertLess(body_median, 16e-9)
        self.assertLess(air_median, body_median)
        periodic_pair_ids = {"x_faces", "y_faces"}
        periodic_node_pairs = [
            pair
            for pair in mesh.periodic_node_pairs
            if str(pair["pair_id"]) in periodic_pair_ids
        ]
        self.assertTrue(
            periodic_pair_ids.issubset(
                {str(pair["pair_id"]) for pair in periodic_node_pairs}
            )
        )
        for pair_id, axis in (("x_faces", 0), ("y_faces", 1)):
            matched_pairs = [
                pair for pair in periodic_node_pairs if str(pair["pair_id"]) == pair_id
            ]
            self.assertTrue(matched_pairs, f"periodic pair {pair_id} has no node mapping")
            expected_offset = np.zeros(3, dtype=np.float64)
            expected_offset[axis] = 40e-9
            for pair in matched_pairs:
                node_a = int(pair["node_a"])
                node_b = int(pair["node_b"])
                self.assertNotEqual(node_a, node_b)
                np.testing.assert_allclose(
                    np.abs(nodes[node_b] - nodes[node_a]),
                    expected_offset,
                    rtol=0.0,
                    atol=coordinate_tolerance,
                    err_msg=f"periodic pair {pair_id} does not map opposite cell faces",
                )

    def test_exact_layer_implicit_airbox_cap_coarsens_far_air(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        geometry = fm.Box(40e-9, 40e-9, 10e-9, name="implicit_cap_box")
        mesh_workflow = {
            "mesh_options": {
                "mesh_strategy": "thin_film_tetrahedral",
                "through_thickness_elements": 3,
                "periodic_pair_ids": ["x_faces", "y_faces"],
                "compute_quality": False,
                "per_element_quality": False,
                "size_fields": [
                    {
                        "kind": "ComponentVolumeConstant",
                        "params": {
                            "GeometryName": geometry.geometry_name,
                            "VIn": 10e-9,
                            "VOut": 20e-9,
                        },
                    }
                ],
            }
        }
        mesh, region_markers, _report = realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[geometry],
            hints=fm.FEM(order=1, hmax=10e-9),
            study_universe={
                "mode": "manual",
                "size": [40e-9, 40e-9, 130e-9],
                "center": [0.0, 0.0, 0.0],
                "airbox_hmin": 2e-9,
                "airbox_growth_rate": 1.3,
            },
            mesh_workflow=mesh_workflow,
        )

        nodes = np.asarray(mesh.nodes, dtype=np.float64)
        cells = np.asarray(mesh.elements, dtype=np.int32)
        markers = np.asarray(mesh.element_markers, dtype=np.int32)
        body_marker = next(
            int(entry["marker"])
            for entry in region_markers
            if entry.get("geometry_name") == geometry.geometry_name
        )
        centroids = np.mean(nodes[cells], axis=1)
        air_mask = markers != body_marker
        near_air = air_mask & (np.abs(centroids[:, 2]) >= 8e-9) & (
            np.abs(centroids[:, 2]) <= 20e-9
        )
        far_air = air_mask & (np.abs(centroids[:, 2]) >= 50e-9)
        self.assertGreater(int(np.count_nonzero(near_air)), 0)
        self.assertGreater(int(np.count_nonzero(far_air)), 0)

        tetrahedra = nodes[cells]
        edge_pairs = ((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3))
        per_tet_median_edge = np.median(
            np.stack(
                [
                    np.linalg.norm(tetrahedra[:, first] - tetrahedra[:, second], axis=1)
                    for first, second in edge_pairs
                ],
                axis=1,
            ),
            axis=1,
        )
        near_air_median = float(np.median(per_tet_median_edge[near_air]))
        far_air_median = float(np.median(per_tet_median_edge[far_air]))
        self.assertGreater(
            far_air_median,
            1.2 * near_air_median,
            "the unauthored outer cap must allow the exact-layer air mesh to coarsen",
        )

    def test_exact_layer_body_target_precedence_survives_air_and_local_fields(self) -> None:
        try:
            import gmsh  # noqa: F401
        except ImportError:
            self.skipTest("gmsh not available")

        def body_xy(mesh: MeshData, markers: list[dict[str, object]], geometry: Geometry):
            marker = next(
                int(entry["marker"])
                for entry in markers
                if entry.get("geometry_name") == geometry.geometry_name
            )
            cells = np.asarray(mesh.elements, dtype=np.int32)
            body_nodes = np.unique(
                cells[np.asarray(mesh.element_markers, dtype=np.int32) == marker]
            )
            return set(
                map(
                    tuple,
                    np.round(np.asarray(mesh.nodes, dtype=np.float64)[body_nodes, :2], 17),
                )
            )

        def realize(
            geometry: Geometry,
            *,
            hint_hmax: float,
            airbox_hmax: float,
            owner_hmax: float | None = None,
            owner_constant_hmax: float | None = None,
            localized_hmax: float | None = None,
        ) -> tuple[set[tuple[float, float]], SharedDomainBuildReport]:
            size_fields: list[dict[str, object]] = []
            if owner_constant_hmax is not None:
                size_fields.append(
                    {
                        "kind": "ComponentVolumeConstant",
                        "params": {
                            "GeometryName": geometry.geometry_name,
                            "VIn": owner_constant_hmax,
                            "VOut": 1.0e22,
                        },
                    }
                )
            if localized_hmax is not None:
                size_fields.append(
                    {
                        "kind": "ComponentRestrictedBox",
                        "params": {
                            "GeometryName": geometry.geometry_name,
                            "VIn": localized_hmax,
                            "VOut": 1.0e22,
                            "XMin": -10e-9,
                            "XMax": 10e-9,
                            "YMin": -10e-9,
                            "YMax": 10e-9,
                            "ZMin": -4e-9,
                            "ZMax": 4e-9,
                        },
                    }
                )
            mesh_workflow: dict[str, object] = {
                "mesh_options": {
                    "mesh_strategy": "thin_film_tetrahedral",
                    "through_thickness_elements": 3,
                    "periodic_pair_ids": ["x_faces", "y_faces"],
                    "compute_quality": False,
                    "per_element_quality": False,
                    "size_fields": size_fields,
                }
            }
            if owner_hmax is not None:
                mesh_workflow["per_geometry"] = [
                    {"geometry": geometry.geometry_name, "hmax": owner_hmax}
                ]
            mesh, markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                geometries=[geometry],
                hints=fm.FEM(order=1, hmax=hint_hmax),
                study_universe={
                    "mode": "manual",
                    "size": [40e-9, 40e-9, 410e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": airbox_hmax,
                },
                mesh_workflow=mesh_workflow,
            )
            return body_xy(mesh, markers, geometry), report

        geometries = (
            fm.Box(40e-9, 40e-9, 10e-9, name="owner_target_box"),
            fm.Difference(
                base=fm.Box(40e-9, 40e-9, 10e-9, name="owner_target_ring_box"),
                tool=fm.Cylinder(
                    radius=8e-9,
                    height=10e-9,
                    name="owner_target_ring_hole",
                ),
                name="owner_target_ring",
            ),
        )
        for geometry in geometries:
            with self.subTest(geometry=geometry.geometry_name):
                baseline_xy, baseline_report = realize(
                    geometry,
                    hint_hmax=20e-9,
                    owner_hmax=20e-9,
                    airbox_hmax=30e-9,
                )
                resolved_xy, resolved_report = realize(
                    geometry,
                    hint_hmax=10e-9,
                    owner_hmax=20e-9,
                    airbox_hmax=30e-9,
                )
                far_air_xy, far_air_report = realize(
                    geometry,
                    hint_hmax=10e-9,
                    owner_hmax=20e-9,
                    airbox_hmax=50e-9,
                )
                manual_owner_xy, manual_owner_report = realize(
                    geometry,
                    hint_hmax=10e-9,
                    owner_constant_hmax=20e-9,
                    airbox_hmax=50e-9,
                )

                for report in (baseline_report, resolved_report, far_air_report):
                    self.assertAlmostEqual(
                        report.effective_per_object_targets[geometry.geometry_name].hmax,
                        20e-9,
                    )
                self.assertAlmostEqual(
                    manual_owner_report.effective_per_object_targets[
                        geometry.geometry_name
                    ].hmax,
                    10e-9,
                )
                self.assertEqual(resolved_xy, baseline_xy)
                self.assertEqual(far_air_xy, resolved_xy)
                self.assertEqual(manual_owner_xy, far_air_xy)

                if isinstance(geometry, fm.Box):
                    localized_xy, localized_report = realize(
                        geometry,
                        hint_hmax=10e-9,
                        owner_hmax=20e-9,
                        airbox_hmax=50e-9,
                        localized_hmax=50e-9,
                    )
                    self.assertIn(
                        "ComponentRestrictedBox",
                        localized_report.used_size_field_kinds,
                    )
                    self.assertEqual(localized_xy, far_air_xy)

    def test_scoped_layer_plane_report_waits_for_postmesh_proof(self) -> None:
        geometry = fm.Box(120e-9, 80e-9, 20e-9, name="thin_box")
        airbox = AirboxOptions(
            size=(120e-9, 80e-9, 80e-9),
            center=(0.0, 0.0, 0.0),
            maximum_element_size=40e-9,
            minimum_element_size=10e-9,
        )
        size_field = {
            "kind": "ComponentRestrictedGradedCylinder",
            "params": {
                "GeometryName": "thin_box",
                "VIn": 3e-9,
                "VOut": 20e-9,
                "TransitionDistance": 5e-9,
                "Radius": 15e-9,
                "Height": 8e-9,
                "Center": [0.0, 0.0, 0.0],
            },
        }
        lower_field = {
            "kind": "ComponentRegionLowerBound",
            "params": {
                "GeometryName": "thin_box",
                "RegionId": "thin_box:core",
                "ShapeKind": "cylinder",
                "Center": [0.0, 0.0, 0.0],
                "Radius": 15e-9,
                "Height": 8e-9,
                "Axis": [0.0, 0.0, 1.0],
                "MinimumElementSize": 8e-9,
            },
        }
        options = MeshOptions(
            mesh_strategy="thin_film_tetrahedral",
            through_thickness_elements=2,
            size_fields=[size_field],
            lower_bound_fields=[lower_field],
        )

        def status_for_current_options(current_options: MeshOptions = options):
            return next(
                status
                for status in mesh_asset_pipeline._build_mesh_operation_statuses(
                    [geometry],
                    current_options,
                    airbox=airbox,
                    build_mode="single_geometry_geo_layered_box",
                    fallbacks_triggered=[],
                )
                if status.kind == "thin_film"
            )

        planned = status_for_current_options()
        self.assertEqual(planned.status, "requested")
        self.assertFalse(planned.details["layer_planes_realized"])
        self.assertEqual(planned.details["layer_plane_verification"], "pending")
        self.assertIsNone(planned.details["resolved_layer_partitions"])

        proof = {
            "_verification_token": _SCOPED_LAYER_PLANE_PROOF_TOKEN,
            "geometry_name": "thin_box",
            "requested_layer_partitions": 2,
            "resolved_layer_partitions": 2,
            "exact_plane_count": 3,
            "layer_planes_m": [-10e-9, 0.0, 10e-9],
            "all_magnetic_nodes_on_requested_planes": True,
            "no_magnetic_tetrahedra_cross_requested_planes": True,
            "verification": "passed",
        }
        size_field[_SCOPED_LAYER_PLANE_PROOF_KEY] = proof
        lower_field[_SCOPED_LAYER_PLANE_PROOF_KEY] = proof
        verified = status_for_current_options()
        self.assertEqual(verified.status, "applied")
        self.assertTrue(verified.details["layer_planes_realized"])
        self.assertEqual(verified.details["layer_plane_verification"], "verified")
        self.assertEqual(verified.details["resolved_layer_partitions"], 2)
        serialized_status = json.dumps(verified.to_dict(), allow_nan=False)
        self.assertNotIn(_SCOPED_LAYER_PLANE_PROOF_KEY, serialized_status)
        self.assertNotIn("_verification_token", serialized_status)

        # A second attempt may reuse the same MeshOptions, geometry, and layer
        # count while changing the sizing input. Its pre-mesh status must not
        # inherit the prior mesh's private proof.
        size_field["params"]["VIn"] = 2e-9
        next_attempt = _fresh_scoped_layer_plane_attempt_options(options)
        self.assertEqual(next_attempt.size_fields[0]["params"]["GeometryName"], "thin_box")
        self.assertEqual(next_attempt.through_thickness_elements, 2)
        self.assertNotIn(_SCOPED_LAYER_PLANE_PROOF_KEY, next_attempt.size_fields[0])
        self.assertNotIn(_SCOPED_LAYER_PLANE_PROOF_KEY, next_attempt.lower_bound_fields[0])
        self.assertIs(options.size_fields[0][_SCOPED_LAYER_PLANE_PROOF_KEY], proof)
        pending_again = status_for_current_options(next_attempt)
        self.assertEqual(pending_again.status, "requested")
        self.assertFalse(pending_again.details["layer_planes_realized"])
        self.assertEqual(pending_again.details["layer_plane_verification"], "pending")
        self.assertIsNone(pending_again.details["resolved_layer_partitions"])
        serialized_premesh_event = json.dumps(
            pending_again.to_dict(), allow_nan=False
        )
        self.assertNotIn(_SCOPED_LAYER_PLANE_PROOF_KEY, serialized_premesh_event)
        self.assertNotIn("_verification_token", serialized_premesh_event)

        raw_metadata_field = {
            "kind": "ComponentRestrictedGradedCylinder",
            "params": {
                "GeometryName": "thin_box",
                "VIn": 2e-9,
                "VOut": 20e-9,
                "TransitionDistance": 5e-9,
                "Radius": 15e-9,
                "Height": 8e-9,
                "Center": [0.0, 0.0, 0.0],
            },
        }
        mesh_workflow = {"mesh_options": {"size_fields": [raw_metadata_field]}}
        built_options = _mesh_options_from_runtime_metadata(
            mesh_workflow,
            geometries=[geometry],
            default_hmax=20e-9,
        )
        self.assertIs(built_options.size_fields[0], raw_metadata_field)
        attempt_options = _fresh_scoped_layer_plane_attempt_options(built_options)
        attempt_field = next(
            field
            for field in attempt_options.size_fields
            if field.get("kind") == "ComponentRestrictedGradedCylinder"
        )
        self.assertIsNot(attempt_field, raw_metadata_field)
        attempt_field[_SCOPED_LAYER_PLANE_PROOF_KEY] = proof
        serialized_metadata = json.dumps(mesh_workflow, allow_nan=False)
        self.assertNotIn(_SCOPED_LAYER_PLANE_PROOF_KEY, serialized_metadata)
        self.assertNotIn("_verification_token", serialized_metadata)
        self.assertNotIn(_SCOPED_LAYER_PLANE_PROOF_KEY, raw_metadata_field)

        # Direct generator callers can reuse MeshOptions without going through
        # asset_pipeline. Cleanup occurs before validation or any Gmsh work.
        with self.assertRaisesRegex(ValueError, "film layer count must be a positive integer"):
            generate_swept_tetrahedral_box_airbox_mesh(
                geometry,
                10e-9,
                0,
                order=1,
                distribution="fixed",
                recombine=False,
                airbox=airbox,
                options=options,
            )
        self.assertNotIn(_SCOPED_LAYER_PLANE_PROOF_KEY, size_field)
        self.assertNotIn(_SCOPED_LAYER_PLANE_PROOF_KEY, lower_field)

    def _run_coincident_ring_with_raw_mesh(self, raw_mesh: MeshData) -> MeshData:
        geometry = fm.Box(4.0e-6, 2.0e-6, 0.2e-6)
        airbox = AirboxOptions(
            size=(4.0e-6, 2.0e-6, 4.0e-6),
            center=(0.0, 0.0, 0.0),
            boundary_marker=99,
        )
        bounds = gmsh_swept._coincident_ring_airbox_bounds(geometry, airbox)
        assert bounds is not None
        scale = 1.0e6
        xmin, ymin, zmin, xmax, ymax, zmax = (value * scale for value in bounds)
        # The production route starts at the source face's body_bottom and
        # resets to that same CAD face before traversing the lower intervals.
        # The mock records each source face explicitly so invalid topology
        # cannot be hidden by a fallback z cursor.
        body_bottom = -0.5 * float(geometry.size[2]) * scale
        surface_planes: dict[int, float] = {}
        next_tag_value = 1

        def next_tag(*_args: object, **_kwargs: object) -> int:
            nonlocal next_tag_value
            tag = next_tag_value
            next_tag_value += 1
            return tag

        def add_plane_surface(_wire_tags):
            tag = next_tag()
            surface_planes[tag] = body_bottom
            return tag

        def extrude(source_entities, _dx, _dy, step, **_kwargs):
            source_surfaces = [
                int(tag) for dimension, tag in source_entities if int(dimension) == 2
            ]
            if len(source_surfaces) != 1 or source_surfaces[0] not in surface_planes:
                raise AssertionError("extrusion must start from one known body or airbox cap")
            top_plane = surface_planes[source_surfaces[0]] + float(step)
            volume_tag = next_tag()
            top_surface_tag = next_tag()
            surface_planes[top_surface_tag] = top_plane
            return [(3, volume_tag), (2, top_surface_tag)]

        def bounding_box(dimension, tag):
            if dimension == 3:
                return [xmin, ymin, zmin, xmax, ymax, zmax]
            plane = surface_planes[int(tag)]
            return [xmin, ymin, plane, xmax, ymax, plane]

        gmsh = Mock()
        gmsh.__version__ = gmsh_swept._MIXED_SHARED_GMSH_VERSION
        gmsh.model.geo.addPoint.side_effect = next_tag
        gmsh.model.geo.addLine.side_effect = next_tag
        gmsh.model.geo.addCurveLoop.side_effect = next_tag
        gmsh.model.geo.addPlaneSurface.side_effect = add_plane_surface
        gmsh.model.geo.extrude.side_effect = extrude
        gmsh.model.getBoundingBox.side_effect = bounding_box
        gmsh.model.getBoundary.return_value = []

        gmsh.model.mesh.field.add.side_effect = next_tag
        with contextlib.ExitStack() as stack:
            for patcher in (
                patch.object(gmsh_swept, "_import_gmsh", return_value=gmsh),
                patch.object(gmsh_swept, "_configure_gmsh_threads"),
                patch.object(
                    gmsh_swept,
                    "_GmshProgressLogger",
                    side_effect=lambda *_args: contextlib.nullcontext(),
                ),
                patch.object(gmsh_swept, "_apply_mesh_options"),
                patch.object(gmsh_swept, "_apply_post_mesh_options"),
                patch.object(gmsh_swept, "_reapply_periodic_surface_mappings"),
                patch.object(gmsh_swept, "_extract_mesh_data", return_value=raw_mesh),
                patch(
                    "fullmag.meshing._gmsh_occ._configure_axis_periodic_surfaces",
                    return_value=[],
                ),
                patch(
                    "fullmag.meshing._gmsh_occ._add_periodic_boundary_physical_groups",
                    return_value=[],
                ),
                patch(
                    "fullmag.meshing._gmsh_layered_tetrahedra.subdivide_layered_prisms",
                ),
            ):
                stack.enter_context(patcher)
            return generate_swept_tetrahedral_box_airbox_mesh(
                geometry,
                0.8e-6,
                1,
                order=1,
                distribution="fixed",
                recombine=False,
                airbox=airbox,
                options=MeshOptions(compute_quality=False),
            )

    def _coincident_ring_raw_tet(
        self,
        *,
        degenerate: bool = False,
        negative: bool = False,
    ) -> MeshData:
        nodes = np.asarray(
            [
                [0.0, 0.0, -0.1],
                [1.0, 0.0, -0.1],
                [0.0, 1.0, -0.1],
                [0.0, 0.0, 0.1],
            ],
            dtype=np.float64,
        )
        if degenerate:
            nodes[2] = [2.0, 0.0, -0.1]
        elements = [[0, 2, 1, 3] if negative else [0, 1, 2, 3]]
        return MeshData.from_legacy_tet4(
            nodes=nodes,
            elements=elements,
            element_markers=[1],
            boundary_faces=[[0, 1, 2], [0, 1, 3], [0, 2, 3], [1, 2, 3]],
            boundary_markers=[99, 99, 99, 99],
        )

    def test_coincident_ring_finalization_rejects_degenerate_and_negative_tets(self) -> None:
        for label, mesh, reason in (
            (
                "zero-volume",
                self._coincident_ring_raw_tet(degenerate=True),
                "degenerate tet4 Jacobian",
            ),
            (
                "negative-orientation",
                self._coincident_ring_raw_tet(negative=True),
                "negative tet4 Jacobian",
            ),
        ):
            with self.subTest(case=label):
                with self.assertRaisesRegex(ValueError, reason):
                    self._run_coincident_ring_with_raw_mesh(mesh)

    def test_coincident_ring_finalization_accepts_positive_tet(self) -> None:
        raw_mesh = self._coincident_ring_raw_tet()
        result = self._run_coincident_ring_with_raw_mesh(raw_mesh)

        result.validate_strict(require_positive_orientation=True)
        self.assertEqual(result.n_elements, 1)
        np.testing.assert_allclose(result.nodes, raw_mesh.nodes / 1.0e6)

    def test_layered_box_marker_collision_precedes_gmsh_and_proof_cleanup(self) -> None:
        proof = object()
        size_field = {
            "kind": "ComponentVolumeConstant",
            _SCOPED_LAYER_PLANE_PROOF_KEY: proof,
        }
        lower_field = {
            "kind": "ComponentRegionLowerBound",
            _SCOPED_LAYER_PLANE_PROOF_KEY: proof,
        }
        options = MeshOptions(
            size_fields=[size_field],
            lower_bound_fields=[lower_field],
        )
        with patch(
            "fullmag.meshing._gmsh_swept._import_gmsh",
            side_effect=AssertionError("Gmsh import must not run"),
        ) as import_gmsh:
            with self.assertRaisesRegex(
                ValueError,
                "shared-domain interface and outer boundary markers must be distinct",
            ):
                generate_swept_tetrahedral_box_airbox_mesh(
                    fm.Box(4.0e-6, 2.0e-6, 0.2e-6),
                    0.8e-6,
                    1,
                    order=1,
                    distribution="fixed",
                    recombine=False,
                    airbox=AirboxOptions(boundary_marker=10),
                    options=options,
                )

        import_gmsh.assert_not_called()
        self.assertIs(size_field[_SCOPED_LAYER_PLANE_PROOF_KEY], proof)
        self.assertIs(lower_field[_SCOPED_LAYER_PLANE_PROOF_KEY], proof)

    def test_thin_film_box_airbox_dispatch_checks_exact_cell_bounds(self) -> None:
        class LayeredRouteReached(BaseException):
            pass

        class OccRouteReached(BaseException):
            pass

        geometry = fm.Box(4e-6, 2e-6, 0.2e-6, name="route_box")
        cases = (
            ("exact_cell", [4e-6, 2e-6, 4e-6], [0.0, 0.0, 0.0], "geometric", True),
            ("lateral_padding", [8e-6, 6e-6, 4e-6], [0.0, 0.0, 0.0], "geometric", True),
            ("shifted_airbox", [8e-6, 6e-6, 4e-6], [0.5e-6, 0.0, 0.0], "geometric", True),
            ("partial_lateral_padding", [8e-6, 2e-6, 4e-6], [0.0, 0.0, 0.0], "geometric", False),
            ("linear_grading", [8e-6, 6e-6, 4e-6], [0.0, 0.0, 0.0], "linear", False),
        )
        for name, size, center, grading, layered in cases:
            with self.subTest(name=name), patch(
                "fullmag.meshing.asset_pipeline.generate_mesh",
                side_effect=LayeredRouteReached,
            ) as generate_layered, patch(
                "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
                side_effect=OccRouteReached,
            ) as generate_occ:
                # Stop at the actual generator boundary. No invented mesh or
                # certificate should make this route-selection check pass.
                with self.assertRaises(LayeredRouteReached if layered else OccRouteReached):
                    realize_fem_domain_mesh_asset_from_components_with_report(
                        geometries=[geometry],
                        hints=fm.FEM(order=1, hmax=0.8e-6),
                        study_universe={
                            "mode": "manual",
                            "size": size,
                            "center": center,
                            "airbox_grading": grading,
                        },
                        mesh_workflow={"mesh_options": {
                            "mesh_strategy": "thin_film_tetrahedral",
                            "through_thickness_elements": 1,
                            "compute_quality": False,
                            "per_element_quality": False,
                        }},
                    )
                if layered:
                    generate_layered.assert_called_once()
                    generate_occ.assert_not_called()
                else:
                    generate_occ.assert_called_once()
                    generate_layered.assert_not_called()

    def test_layered_box_accepts_distinct_outer_boundary_marker(self) -> None:
        mesh = object()
        airbox = AirboxOptions(
            size=(4.0e-6, 2.0e-6, 4.0e-6),
            center=(0.0, 0.0, 0.0),
            boundary_marker=99,
        )
        with patch(
            "fullmag.meshing._gmsh_swept._generate_coincident_ring_airbox_mesh",
            return_value=mesh,
        ) as generate_partitioned, patch(
            "fullmag.meshing._gmsh_swept._import_gmsh",
            side_effect=AssertionError("Gmsh import must not run"),
        ) as import_gmsh:
            result = generate_swept_tetrahedral_box_airbox_mesh(
                fm.Box(4.0e-6, 2.0e-6, 0.2e-6),
                0.8e-6,
                1,
                order=1,
                distribution="fixed",
                recombine=False,
                airbox=airbox,
                options=MeshOptions(),
            )

        self.assertIs(result, mesh)
        generate_partitioned.assert_called_once()
        import_gmsh.assert_not_called()

    def test_edge_midpoint_density_sample_preserves_coarse_in_region_edge(self) -> None:
        nodes = np.asarray(
            [
                [-20.0, 0.0, 0.0],
                [20.0, 0.0, 0.0],
                [0.0, 20.0, 10.0],
                [0.0, -20.0, 10.0],
            ],
            dtype=np.float64,
        ) * 1e-9
        mesh = SimpleNamespace(
            nodes=nodes,
            elements=np.asarray(
                [[0, 1, 2, 3], [0, 1, 2, 3]],
                dtype=np.int32,
            ),
            element_markers=np.asarray([1, 0], dtype=np.int32),
        )

        centroid_region, _centroid_bulk = _tet_edge_lengths_by_cylinder_scope(
            mesh,
            1,
            radius=15e-9,
            half_height=4e-9,
        )
        midpoint_region, midpoint_bulk = _tet_edge_lengths_by_cylinder_scope(
            mesh,
            1,
            radius=15e-9,
            half_height=4e-9,
            classify_edges_by_midpoint=True,
        )

        # The tet centroid is at z=5 nm, outside the region; the 40 nm edge
        # midpoint is at the origin and must remain visible as a coarse sample.
        self.assertEqual(centroid_region, [])
        self.assertEqual(len(midpoint_region), 1)
        np.testing.assert_allclose(
            midpoint_region,
            [40e-9],
            rtol=0.0,
            atol=1e-24,
        )
        self.assertGreater(float(np.median(midpoint_region)), 12e-9)
        self.assertEqual(len(midpoint_bulk), 5)

    def test_direct_layered_box_region_floor_beats_eligible_upper_actual_density(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        body = fm.Box(120e-9, 80e-9, 20e-9, name="thin_box")
        core_shape = {
            "kind": "cylinder",
            "radius": 15e-9,
            "height": 8e-9,
            "center": [0.0, 0.0, 0.0],
            "axis": [0.0, 0.0, 1.0],
        }
        object_regions = [
            {
                "region_id": "thin_box:refinement",
                "owner_object": "thin_box",
                "enabled": True,
                "shape": core_shape,
                "mesh_policy": {
                    "maximum_element_size": 3e-9,
                    "minimum_element_size": 1.5e-9,
                    "transition_distance": 5e-9,
                    "order": 1,
                },
            },
            {
                "region_id": "thin_box:floor-only",
                "owner_object": "thin_box",
                "enabled": True,
                "shape": dict(core_shape),
                "mesh_policy": {"minimum_element_size": 8e-9},
            },
        ]
        recipes = {"thin_box": PerObjectMeshRecipe(hmax=20e-9, hmin=5e-9)}
        routes = (
            (
                "thin_film_tetrahedral",
                2,
                [120e-9, 80e-9, 80e-9],
            ),
            (
                "free_tetrahedral",
                None,
                [220e-9, 180e-9, 100e-9],
            ),
        )
        for strategy, layer_count, airbox_size in routes:
            with self.subTest(strategy=strategy):
                mesh_options = {"mesh_strategy": strategy}
                if layer_count is not None:
                    mesh_options["through_thickness_elements"] = layer_count
                mesh_workflow = {
                    "single_geometry_occ_direct": True,
                    "mesh_options": {
                        **mesh_options,
                        "scene_problem_patch": {"object_regions": object_regions},
                    },
                    "per_geometry": [{"geometry": "thin_box", "hmax": 20e-9}],
                }
                study_universe = {
                    "mode": "manual",
                    "size": airbox_size,
                    "center": [0.0, 0.0, 0.0],
                    "airbox_hmax": 40e-9,
                    "airbox_hmin": 10e-9,
                }
                mesh, _region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
                    geometries=[body],
                    hints=fm.FEM(order=1, hmax=20e-9),
                    study_universe=study_universe,
                    per_object_recipes=recipes,
                    mesh_workflow=mesh_workflow,
                )

                self.assertEqual(
                    report.build_mode,
                    "single_geometry_geo_layered_box"
                    if strategy == "thin_film_tetrahedral"
                    else "single_geometry_occ",
                )
                serialized_report = json.dumps(report.to_dict(), allow_nan=False)
                serialized_metadata = json.dumps(mesh_workflow, allow_nan=False)
                self.assertNotIn(_SCOPED_LAYER_PLANE_PROOF_KEY, serialized_report)
                self.assertNotIn("_verification_token", serialized_report)
                self.assertNotIn(_SCOPED_LAYER_PLANE_PROOF_KEY, serialized_metadata)
                self.assertNotIn("_verification_token", serialized_metadata)
                if strategy == "thin_film_tetrahedral":
                    thin_film_status = next(
                        status
                        for status in report.operation_statuses
                        if status.kind == "thin_film" and status.scope == "thin_box"
                    )
                    self.assertEqual(thin_film_status.status, "applied")
                    self.assertEqual(
                        thin_film_status.requested_method,
                        "thin_film_tetrahedral",
                    )
                    self.assertEqual(
                        thin_film_status.actual_method,
                        "geo_layer_partitioned_tetrahedral",
                    )
                    self.assertEqual(
                        thin_film_status.details["through_thickness_elements"],
                        layer_count,
                    )
                    self.assertEqual(
                        thin_film_status.details["resolved_layer_partitions"],
                        layer_count,
                    )
                    self.assertTrue(thin_film_status.details["layer_planes_realized"])
                    self.assertEqual(
                        thin_film_status.details["layer_plane_verification"],
                        "verified",
                    )
                    self.assertTrue(
                        np.allclose(
                            thin_film_status.details["resolved_layer_planes_m"],
                            np.linspace(-10e-9, 10e-9, layer_count + 1),
                            rtol=0.0,
                            atol=1e-15,
                        )
                    )
                    self.assertEqual(
                        thin_film_status.details["layer_mesh_mode"],
                        "unstructured_tetrahedra_per_layer_volume",
                    )
                    diagnostic = next(
                        item
                        for item in report.thin_film_diagnostics
                        if item.geometry_name == "thin_box"
                    )
                    self.assertEqual(
                        diagnostic.actual_method,
                        "geo_layer_partitioned_tetrahedral",
                    )

                    body_mask = np.asarray(mesh.element_markers) == 1
                    body_elements = np.asarray(mesh.elements)[body_mask]
                    self.assertGreater(len(body_elements), 0)
                    body_nodes = np.unique(body_elements.reshape(-1))
                    layer_planes = np.linspace(-10e-9, 10e-9, layer_count + 1)
                    plane_tolerance = 1e-15
                    body_node_z = np.asarray(mesh.nodes)[body_nodes, 2]
                    plane_incidence = [
                        np.count_nonzero(np.abs(body_node_z - plane) <= plane_tolerance)
                        for plane in layer_planes
                    ]
                    self.assertEqual(len(plane_incidence), layer_count + 1)
                    self.assertTrue(all(count > 0 for count in plane_incidence))
                    node_plane_distance = np.min(
                        np.abs(body_node_z[:, None] - layer_planes[None, :]),
                        axis=1,
                    )
                    self.assertTrue(np.all(node_plane_distance <= plane_tolerance))
                    body_cell_z = np.asarray(mesh.nodes)[body_elements, 2]
                    for plane in layer_planes[1:-1]:
                        crosses_plane = (
                            np.min(body_cell_z, axis=1) < plane - plane_tolerance
                        ) & (
                            np.max(body_cell_z, axis=1) > plane + plane_tolerance
                        )
                        self.assertFalse(np.any(crosses_plane))
                    body_centroid_z = np.mean(body_cell_z, axis=1)
                    for lower_plane, upper_plane in zip(
                        layer_planes[:-1], layer_planes[1:], strict=True
                    ):
                        self.assertGreater(
                            np.count_nonzero(
                                (body_centroid_z >= lower_plane - plane_tolerance)
                                & (body_centroid_z <= upper_plane + plane_tolerance)
                            ),
                            0,
                        )
                self.assertEqual(report.authored_regions_count, 2)
                self.assertEqual(report.realized_regions_count, 2)
                scoped_lowers = [
                    field
                    for field in report.size_fields_realized
                    if field["role"] == "lower_bound"
                    and field["source"] == "region_mesh_policy"
                    and field["target"] == "thin_box"
                ]
                self.assertEqual(len(scoped_lowers), 2, report.to_dict())
                self.assertTrue(all(field["status"] == "applied" for field in scoped_lowers))
                body_lowers = [
                    field
                    for field in report.size_fields_realized
                    if field["role"] == "lower_bound"
                    and field["source"] == "per_object_mesh_recipe"
                    and field["target"] == "thin_box"
                ]
                self.assertEqual(len(body_lowers), 1, report.to_dict())
                self.assertEqual(body_lowers[0]["status"], "applied")

                region_radius_m = 15e-9
                region_half_height_m = 4e-9
                sample_membership = (
                    "edge_midpoint"
                    if strategy == "thin_film_tetrahedral"
                    else "tetrahedron_centroid"
                )
                region_lengths, bulk_lengths = _tet_edge_lengths_by_cylinder_scope(
                    mesh,
                    1,
                    radius=region_radius_m,
                    half_height=region_half_height_m,
                    classify_edges_by_midpoint=(
                        strategy == "thin_film_tetrahedral"
                    ),
                )
                region_median_m = (
                    float(np.median(region_lengths)) if region_lengths else None
                )
                bulk_median_m = (
                    float(np.median(bulk_lengths)) if bulk_lengths else None
                )
                region_median_failed = (
                    region_median_m is not None
                    and not 4e-9 <= region_median_m <= 12e-9
                )
                bulk_median_failed = (
                    bulk_median_m is not None and bulk_median_m < 10e-9
                )
                density_failed = (
                    not region_lengths
                    or not bulk_lengths
                    or region_median_failed
                    or bulk_median_failed
                )
                density_failure_message = None
                if density_failed:
                    nodes = np.asarray(mesh.nodes, dtype=np.float64)
                    elements = np.asarray(mesh.elements, dtype=np.int32)
                    element_markers = np.asarray(mesh.element_markers, dtype=np.int32)
                    body_mask = element_markers == 1
                    body_elements = elements[body_mask]
                    body_nodes = np.unique(body_elements.reshape(-1))
                    layer_planes_m = (
                        np.linspace(-10e-9, 10e-9, layer_count + 1).tolist()
                        if layer_count is not None
                        else None
                    )
                    layer_plane_node_counts = (
                        [
                            int(
                                np.count_nonzero(
                                    np.abs(nodes[body_nodes, 2] - plane) <= 1e-15
                                )
                            )
                            for plane in layer_planes_m
                        ]
                        if layer_planes_m is not None
                        else None
                    )
                    layer_cell_counts = None
                    if layer_planes_m is not None:
                        body_centroid_z = nodes[body_elements, 2].mean(axis=1)
                        layer_cell_counts = [
                            int(
                                np.count_nonzero(
                                    (body_centroid_z >= lower - 1e-15)
                                    & (body_centroid_z <= upper + 1e-15)
                                )
                            )
                            for lower, upper in zip(
                                layer_planes_m[:-1],
                                layer_planes_m[1:],
                                strict=True,
                            )
                        ]
                    edge_midpoint_coverage = _tet_edge_midpoint_coverage_summary(
                        mesh,
                        1,
                        radius=region_radius_m,
                        half_height=region_half_height_m,
                    )
                    realized_field_statuses = [
                        {
                            key: field.get(key)
                            for key in (
                                "kind",
                                "role",
                                "source",
                                "target",
                                "status",
                                "reason",
                            )
                            if key in field
                        }
                        for field in report.size_fields_realized
                    ]
                    failure_summary = {
                        "strategy": strategy,
                        "build_mode": report.build_mode,
                        "airbox_size_m": list(airbox_size),
                        "body_cell_count": int(len(body_elements)),
                        "body_node_count": int(len(body_nodes)),
                        "requested_layer_count": layer_count,
                        "requested_layer_planes_m": layer_planes_m,
                        "body_node_count_per_layer_plane": layer_plane_node_counts,
                        "body_cell_count_per_layer": layer_cell_counts,
                        "region_radius_m": region_radius_m,
                        "region_half_height_m": region_half_height_m,
                        "sample_membership": sample_membership,
                        "region_edge_count": int(len(region_lengths)),
                        "bulk_edge_count": int(len(bulk_lengths)),
                        "region_median_edge_length_m": region_median_m,
                        "bulk_median_edge_length_m": bulk_median_m,
                        "edge_midpoint_coverage": edge_midpoint_coverage,
                        "realized_size_field_statuses": realized_field_statuses,
                    }
                    failure_evidence = {
                        **failure_summary,
                        "mesh_workflow": mesh_workflow,
                        "mesh_build_report": report.to_dict(),
                    }
                    artifact_root = os.environ.get(
                        "FULLMAG_MESH_FAILURE_ARTIFACT_DIR"
                    )
                    if artifact_root:
                        artifact_dir = (
                            Path(artifact_root)
                            / "direct-layered-box-region-floor-actual-density"
                            / strategy
                        )
                        failure_summary["artifact_dir"] = str(artifact_dir)
                        failure_evidence["artifact_dir"] = str(artifact_dir)
                        try:
                            _write_density_failure_capture(
                                artifact_dir,
                                test_id=self.id(),
                                nodes=nodes,
                                elements=elements,
                                element_markers=element_markers,
                                magnetic_marker=1,
                                cylinder_radius=region_radius_m,
                                cylinder_half_height=region_half_height_m,
                                region_edge_lengths=region_lengths,
                                bulk_edge_lengths=bulk_lengths,
                                evidence_context=failure_evidence,
                                sample_membership=sample_membership,
                            )
                        except Exception as capture_error:
                            failure_summary["artifact_capture_error"] = (
                                f"{type(capture_error).__name__}: {capture_error}"
                            )
                    density_failure_message = (
                        "density failure evidence: "
                        + json.dumps(
                            failure_summary,
                            allow_nan=False,
                            separators=(",", ":"),
                        )
                    )
                self.assertTrue(region_lengths, density_failure_message)
                self.assertTrue(bulk_lengths, density_failure_message)
                self.assertGreaterEqual(
                    float(np.median(region_lengths)), 4e-9, density_failure_message
                )
                self.assertLessEqual(
                    float(np.median(region_lengths)), 12e-9, density_failure_message
                )
                self.assertGreaterEqual(
                    float(np.median(bulk_lengths)), 10e-9, density_failure_message
                )
                self.assertGreater(
                    np.count_nonzero(np.asarray(mesh.element_markers) == 0),
                    0,
                )

    def test_disabled_policy_invariance(self) -> None:
        try:
            import gmsh
        except ImportError:
            self.skipTest("gmsh not available")

        waveguide = fm.ArchWaveguide(
            length=180e-9,
            width=60e-9,
            height=40e-9,
            arch_height=0.0,
            name="waveguide",
        )

        # Disabled region policy
        object_regions = [
            {
                "owner_object": "waveguide",
                "enabled": False,
                "shape": {
                    "kind": "cylinder",
                    "radius": 15e-9,
                    "height": 10e-9,
                    "center": [0.0, 0.0, 0.0],
                    "axis": [0.0, 0.0, 1.0],
                },
                "mesh_policy": {
                    "maximum_element_size": 3e-9,
                    "minimum_element_size": 1.5e-9,
                    "transition_distance": 5e-9,
                    "order": 1,
                },
            }
        ]

        per_object_recipes = {
            "waveguide": PerObjectMeshRecipe(hmax=20e-9, hmin=5e-9),
        }
        study_universe = {
            "mode": "manual",
            "size": [400e-9, 200e-9, 100e-9],
            "center": [0.0, 0.0, 0.0],
            "airbox_hmax": 50e-9,
            "airbox_hmin": 10e-9,
        }

        mesh_workflow = {
            "mesh_options": {
                "scene_problem_patch": {
                    "object_regions": object_regions
                }
            }
        }

        mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[waveguide],
            hints=fm.FEM(order=1, hmax=20e-9),
            study_universe=study_universe,
            per_object_recipes=None,
            mesh_workflow=mesh_workflow,
        )

        waveguide_marker = None
        for entry in region_markers:
            if entry.get("geometry_name") == "waveguide":
                waveguide_marker = entry.get("marker")
        self.assertIsNotNone(waveguide_marker)

        # Calculate edge lengths everywhere in the waveguide
        nodes = mesh.nodes
        elements = mesh.elements
        element_markers = mesh.element_markers

        edge_lengths = []
        for i, tet in enumerate(elements):
            if element_markers[i] != waveguide_marker:
                continue
            edges = [
                (tet[0], tet[1]), (tet[0], tet[2]), (tet[0], tet[3]),
                (tet[1], tet[2]), (tet[1], tet[3]), (tet[2], tet[3])
            ]
            for u, v in edges:
                edge_lengths.append(np.linalg.norm(nodes[u] - nodes[v]))

        self.assertTrue(len(edge_lengths) > 0)
        median_overall = np.median(edge_lengths)

        # Assert no refinement is applied (median is close to bulk/20e-9 and certainly coarse)
        self.assertGreaterEqual(median_overall, 10e-9)


class MeshFailureDiagnosticTests(unittest.TestCase):
    def test_structured_permission_error_keeps_context_without_exception_notes(self) -> None:
        import errno

        class PermissionErrorWithoutNotes(PermissionError):
            add_note = None

        final_error = PermissionErrorWithoutNotes(errno.EACCES, "denied", "surface.stl")
        original_message = str(final_error)
        original_args = final_error.args
        primary_error = ValueError("primary quality evidence")
        component_error = RuntimeError("component fallback evidence")
        mesh_asset_pipeline._retain_mesh_fallback_failures(
            final_error,
            primary_error=primary_error,
            component_fallback_error=component_error,
        )
        self.assertEqual(final_error.args, original_args)
        self.assertEqual(final_error.errno, errno.EACCES)
        self.assertEqual(final_error.strerror, "denied")
        self.assertEqual(final_error.filename, "surface.stl")
        self.assertEqual(str(final_error), original_message)
        failure_text = mesh_asset_pipeline._mesh_build_failure_text(final_error)
        self.assertTrue(failure_text.startswith(original_message))
        self.assertIn("primary mesh/quality failure: ValueError: primary quality evidence", failure_text)
        self.assertIn("component-aware STL fallback failure: RuntimeError: component fallback evidence", failure_text)
        notes = final_error._fullmag_mesh_fallback_notes
        self.assertEqual(len(notes), 2)
        self.assertTrue(all(len(note) <= 1200 for note in notes))

    def test_validate_strict_emits_bounded_si_evidence_for_rejected_tet4(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [9.0e-11, 0.0, 0.0],
                    [0.0, 9.0e-11, 0.0],
                    [0.0, 0.0, 9.0e-11],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([41], dtype=np.int32),
            boundary_faces=np.zeros((0, 3), dtype=np.int32),
            boundary_markers=np.zeros((0,), dtype=np.int32),
        )

        with self.assertRaisesRegex(ValueError, "degenerate tet4 Jacobian") as raised:
            mesh.validate_strict(
                eps_volume=FEM_TOPOLOGY_VOLUME_EPS,
                _evidence_coordinate_scale_to_m=1.0,
            )

        message = str(raised.exception)
        self.assertTrue(
            message.startswith(
                "mesh CSR cell 0 global ordinal 0 has degenerate tet4 Jacobian"
            )
        )
        self.assertIn("node_indices=[0, 1, 2, 3]", message)
        self.assertIn("coordinates_m=[[0.000000000e+00", message)
        self.assertIn("determinant_m3=7.290000000e-31", message)
        self.assertIn("epsilon_m3=1.000000000e-30", message)
        self.assertIn("edge_min_m=9.000000000e-11", message)
        self.assertIn("edge_max_m=1.272792206e-10", message)
        self.assertIn("diameter_m=1.272792206e-10", message)
        self.assertIn("element_marker=41", message)
        self.assertLess(len(message), 1500)

    def test_validate_strict_keeps_valid_mesh_unchanged_with_si_evidence_enabled(self) -> None:
        mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [9.0e-9, 0.0, 0.0],
                    [0.0, 9.0e-9, 0.0],
                    [0.0, 0.0, 9.0e-9],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([7], dtype=np.int32),
            boundary_faces=np.asarray(
                [[0, 1, 2], [0, 1, 3], [0, 2, 3], [1, 2, 3]],
                dtype=np.int32,
            ),
            boundary_markers=np.asarray([1, 1, 1, 1], dtype=np.int32),
        )
        nodes_before = np.array(mesh.nodes, copy=True)
        elements_before = np.array(mesh.elements, copy=True)
        markers_before = np.array(mesh.element_markers, copy=True)

        result = mesh.validate_strict(_evidence_coordinate_scale_to_m=1.0)

        self.assertIsNone(result)
        np.testing.assert_array_equal(mesh.nodes, nodes_before)
        np.testing.assert_array_equal(mesh.elements, elements_before)
        np.testing.assert_array_equal(mesh.element_markers, markers_before)

    def test_failed_conformal_occ_and_both_stl_fallbacks_are_retained(self) -> None:
        geometry = fm.Box((40e-9, 30e-9, 10e-9), name="diagnostic_body")
        rejected_mesh = MeshData.from_legacy_tet4(
            nodes=np.asarray(
                [
                    [0.0, 0.0, 0.0],
                    [9.0e-11, 0.0, 0.0],
                    [0.0, 9.0e-11, 0.0],
                    [0.0, 0.0, 9.0e-11],
                ],
                dtype=np.float64,
            ),
            elements=np.asarray([[0, 1, 2, 3]], dtype=np.int32),
            element_markers=np.asarray([13], dtype=np.int32),
            boundary_faces=np.zeros((0, 3), dtype=np.int32),
            boundary_markers=np.zeros((0,), dtype=np.int32),
        )
        primary_result = SharedDomainMeshResult(
            mesh=rejected_mesh,
            component_marker_tags={"diagnostic_body": 1},
            component_volume_tags={"diagnostic_body": [1]},
            component_surface_tags={"diagnostic_body": [1]},
            interface_surface_tags=[1],
            outer_boundary_surface_tags=[2],
        )
        component_fallback_error = RuntimeError(
            "component-aware fallback sentinel"
        )
        concatenated_fallback_error = ValueError(
            "facet 22180 cannot derive a canonical role from volume adjacency []"
        )

        class _FakeSurface:
            vertices = np.asarray(
                [
                    [-20e-9, -15e-9, -5e-9],
                    [20e-9, -15e-9, -5e-9],
                    [-20e-9, 15e-9, -5e-9],
                    [-20e-9, -15e-9, 5e-9],
                ],
                dtype=np.float64,
            )

            def export(self, path: Path, *, file_type: str) -> None:
                assert file_type == "stl_ascii"
                path.write_text("solid diagnostic\nendsolid diagnostic\n", encoding="utf-8")

        fake_trimesh = SimpleNamespace(
            util=SimpleNamespace(
                concatenate=lambda _surfaces: _FakeSurface(),
            )
        )

        with patch(
            "fullmag.meshing._gmsh_occ.is_occ_compatible",
            return_value=True,
        ), patch(
            "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
            return_value=primary_result,
        ), patch(
            "fullmag.meshing.asset_pipeline.generate_shared_domain_mesh_from_components",
            side_effect=component_fallback_error,
        ), patch(
            "fullmag.meshing.asset_pipeline._import_trimesh",
            return_value=fake_trimesh,
        ), patch(
            "fullmag.meshing.asset_pipeline._geometry_to_trimesh",
            return_value=_FakeSurface(),
        ), patch(
            "fullmag.meshing.asset_pipeline._sanitize_surface_mesh_for_stl_export",
            side_effect=lambda surface: surface,
        ), patch(
            "fullmag.meshing.gmsh_bridge.generate_mesh_from_file",
            side_effect=concatenated_fallback_error,
        ), patch(
            "fullmag.meshing.asset_pipeline.emit_progress_event",
        ) as emit_progress_event_mock, patch(
            "fullmag.meshing.asset_pipeline.emit_progress",
        ):
            with self.assertRaises(ValueError) as raised:
                realize_fem_domain_mesh_asset_from_components_with_report(
                    geometries=[geometry],
                    hints=fm.FEM(order=1, hmax=20e-9),
                    study_universe={
                        "mode": "manual",
                        "size": [120e-9, 100e-9, 60e-9],
                        "center": [0.0, 0.0, 0.0],
                        "airbox_hmax": 40e-9,
                        "airbox_hmin": 10e-9,
                    },
                    mesh_workflow={
                        "mesh_options": {"algorithm_3d": ALGO_3D_FRONTAL},
                    },
                )

        self.assertIs(raised.exception, concatenated_fallback_error)
        self.assertTrue(
            str(raised.exception).startswith(
                "facet 22180 cannot derive a canonical role"
            )
        )
        self.assertIs(raised.exception.__cause__, component_fallback_error)
        notes = getattr(raised.exception, "__notes__", [])
        rendered = "\n".join([str(raised.exception), *notes])
        self.assertTrue(all(len(note) <= 1200 for note in notes))
        self.assertIn("primary mesh/quality failure: ValueError", rendered)
        self.assertIn("coordinates_m=", rendered)
        self.assertIn(
            "component-aware STL fallback failure: RuntimeError: "
            "component-aware fallback sentinel",
            rendered,
        )
        failure_event = next(
            call.args[0]
            for call in emit_progress_event_mock.call_args_list
            if call.args[0].get("kind") == "mesh_build_failed"
        )
        self.assertIn("facet 22180 cannot derive", failure_event["error"])
        self.assertIn("coordinates_m=", failure_event["error"])
        self.assertIn("component-aware fallback sentinel", failure_event["error"])


if __name__ == "__main__":
    unittest.main()
