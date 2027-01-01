from __future__ import annotations

import hashlib
import json
from dataclasses import dataclass
from dataclasses import replace as _dc_replace
from enum import Enum
import math
import tempfile
import warnings
from pathlib import Path
from typing import Any, Mapping, Sequence

import numpy as np

from fullmag._progress import emit_progress, emit_progress_event
from fullmag.model.discretization import FDM, FEM, PerObjectMeshRecipe, SharedMeshAssemblyPolicy
from fullmag.model.domain_frame import geometry_bounds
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

from ._gmsh_stl_shells import StlTopologyError
from ._quadratic_mesh import join_quadratic_geometry
from ._gmsh_quadratic import GeometryOrder, geometry_order_options
from ._stl_shells import stl_summary
from .gmsh_bridge import (
    ALGO_2D_FRONTAL_DELAUNAY,
    ALGO_3D_DELAUNAY,
    ALGO_3D_FRONTAL,
    ALGO_3D_HXT,
    AirboxOptions,
    ComponentDescriptor,
    MeshData,
    MeshOptions,
    SharedDomainMeshResult,
    generate_mesh,
    generate_mesh_from_file,
    generate_shared_domain_mesh_from_components,
)
from ._gmsh_swept import (
    THIN_FILM_SCOPED_LAYER_PARTITION_UNSUPPORTED,
    THIN_FILM_SCOPED_LAYER_PARTITION_UNSUPPORTED_REASON,
    _SCOPED_LAYER_PLANE_PROOF_KEY,
    _coincident_ring_airbox_bounds,
    _disconnected_mixed_p1_pair,
    _fresh_scoped_layer_plane_attempt_options,
    _has_component_scoped_size_fields,
    _is_box_cylinder_ring,
    _layered_box_airbox_bounds,
    _mixed_v2_transition_shell_parameters_m,
    _mixed_v2_body_aabb,
    CoaxialStackLayerSpec,
    attach_disconnected_mixed_p1_certificate_v2,
    generate_disconnected_mixed_p1_mesh,
    generate_pure_prism_box_airbox_mesh,
    generate_swept_frustum_stack_mesh,
    generate_swept_hex_shared_domain_mesh,
    _supports_scoped_layer_partitioned_box,
)
from ._gmsh_extraction import recertify_tet4_quality_reports
from ._gmsh_types import (
    RF_P1_VOLUME_FLOOR_M3,
    MeshQualityReport,
    _MIXED_CELL_LOCAL_FACETS,
    _NEUTRAL_OBJECT_MESH_CONTROLS,
    _is_default_mesh_control,
    mesh_size_preset_scale,
)
from .surface_assets import (
    _geometry_to_trimesh, _import_trimesh, _imported_source, build_surface_preview_payload,
)
from .voxelization import VoxelMaskData, voxelize_geometry


class MeshQualityUnavailableError(ValueError):
    """Blocking error when topology mutation invalidates an old quality report."""

    def __init__(self, *, context: str, old_element_count: int, new_element_count: int) -> None:
        self.code = "quality_unavailable_after_topology_mutation"
        self.pointer = "/quality"
        self.context = context
        self.old_element_count = int(old_element_count)
        self.new_element_count = int(new_element_count)
        super().__init__(
            f"{self.code} at {self.pointer}: {context} removed cells after quality "
            f"extraction ({old_element_count} -> {new_element_count}); recertify quality "
            "before publishing the mutated mesh"
        )

    def to_dict(self) -> dict[str, object]:
        """Return a stable quality-failure envelope for API/CI consumers."""

        return {
            "schema_version": "mesh_quality_failure.v2",
            "code": self.code,
            "pointer": self.pointer,
            "metric_id": "quality",
            "threshold": None,
            "observed": None,
            "comparator": "must_be_recertified",
            "family": None,
            "material_region": None,
            "zone": None,
            "element_ordinals": [],
            "policy_fingerprint": None,
            "topology_fingerprint": None,
            "evidence_path": None,
            "details": {
                "context": self.context,
                "old_element_count": self.old_element_count,
                "new_element_count": self.new_element_count,
            },
        }


def _rekey_per_domain_quality_for_markers(
    source_markers: np.ndarray | list[int],
    assigned_markers: np.ndarray | list[int],
    per_domain_quality: Mapping[int, MeshQualityReport] | None,
) -> dict[int, MeshQualityReport] | None:
    """Rekey reports only when classification preserves whole marker scopes.

    A one-to-one marker relabel preserves each report's exact population and
    percentiles. A split or merge needs aligned per-element samples, so this
    helper returns unavailable instead of attaching a report to the wrong
    final marker.
    """
    if per_domain_quality is None:
        return None
    source = np.asarray(source_markers, dtype=np.uint32).reshape(-1)
    assigned = np.asarray(assigned_markers, dtype=np.uint32).reshape(-1)
    if source.shape != assigned.shape or source.size == 0:
        return None
    source_to_target: dict[int, int] = {}
    targets: set[int] = set()
    for source_marker in np.unique(source):
        mapped = np.unique(assigned[source == source_marker])
        if mapped.size != 1:
            return None
        target_marker = int(mapped[0])
        if target_marker in targets:
            return None
        targets.add(target_marker)
        source_to_target[int(source_marker)] = target_marker
    if len(source_to_target) != len(per_domain_quality):
        return None
    remapped: dict[int, MeshQualityReport] = {}
    for source_marker, target_marker in source_to_target.items():
        report = per_domain_quality.get(source_marker)
        if report is None or target_marker in remapped:
            return None
        remapped[target_marker] = report
    return remapped


def _quality_reports_for_final_mixed_markers(
    mesh: MeshData,
    assigned_markers: np.ndarray | list[int],
) -> dict[int, MeshQualityReport] | None:
    """Keep exact marker reports or recompute them from aligned cell arrays."""
    remapped = _rekey_per_domain_quality_for_markers(
        mesh.element_markers,
        assigned_markers,
        mesh.per_domain_quality,
    )
    if remapped is not None:
        return remapped
    quality = mesh.quality
    if quality is None or quality.element_sicn is None or quality.element_volume is None:
        return None
    sicn = np.asarray(quality.element_sicn, dtype=np.float64)
    volumes = np.asarray(quality.element_volume, dtype=np.float64)
    if sicn.size != mesh.n_elements or volumes.size != mesh.n_elements:
        return None
    if quality.element_gamma is None:
        gamma = np.full(mesh.n_elements, np.nan, dtype=np.float64)
    else:
        gamma = np.asarray(quality.element_gamma, dtype=np.float64)
        if gamma.size != mesh.n_elements:
            return None
    return extract_per_domain_quality(
        np.asarray(assigned_markers, dtype=np.uint32),
        sicn,
        gamma,
        volumes,
        np.asarray(mesh.cell_types, dtype=np.str_),
    )

# PR 2: target resolution extracted into _mesh_targets
from ._mesh_targets import (
    MeshOperationStatus,
    ResolvedAirboxTarget,
    ResolvedObjectPreviewTarget,
    ResolvedSharedDomainTargets,
    SharedDomainBuildReport,
    _unique_size_field_kinds,
    resolve_object_preview_target,
    resolve_shared_domain_targets,
)
from ._gmsh_extraction import (
    build_per_domain_quality_from_mesh_arrays,
    extract_per_domain_quality,
)
from .mesh_build_report import _build_mesh_operation_statuses, _build_shared_domain_build_report
from ._airbox_feature_fields import require_no_airbox_feature_refinement
from ._mesh_targets import (
    _canonicalize_geometry_owner_mapping as _canonicalize_geometry_owner_mapping,
    _coerce_positive_float as _coerce_positive_float,
    _geometry_owner_alias_index as _geometry_owner_alias_index,
    _geometry_name_aliases as _geometry_name_aliases,
    _resolve_geometry_owner_name as _resolve_geometry_owner_name,
    _resolve_per_geometry_overrides as _resolve_per_geometry_overrides,
    _resolve_requested_partition_hmaxs as _mesh_targets_resolve_partition_hmaxs,
)

# PR 3: size-field planning extracted into _size_field_plan
from ._size_field_plan import (
    _NO_OP_FIELD_SIZE as _NO_OP_FIELD_SIZE,
    _build_field_stack as _build_field_stack,
    _build_interface_fields as _build_interface_fields,
    _build_manual_hotspot_fields as _build_manual_hotspot_fields,
    _build_object_bulk_fields as _build_object_bulk_fields,
    _build_transition_fields as _build_transition_fields,
    _legacy_box_size_fields,
    _mesh_options_from_runtime_metadata as _mesh_options_from_runtime_metadata,
    _resolve_per_object_mesh_options as _resolve_per_object_mesh_options,
)

_DEFAULT_AIRBOX_GROWTH_RATE = 1.3
_DEFAULT_AIRBOX_GRADING = "geometric"
# Build modes whose air layers come from explicit level sets (note 0107).
_AIRBOX_FEATURE_UNSUPPORTED_BUILD_MODES = frozenset(
    {
        "multi_geometry_geo_mixed_v2",
        "pure_prism_extruded_shared_domain",
        "single_geometry_geo_mixed",
        "single_geometry_geo_ring",
        "single_geometry_geo_layered_box",
    }
)
_SIZE_DISTRIBUTION_HISTOGRAM_BINS = 30
_FROZEN_MAGNETIC_SUBMESH_MODE = "generated_frozen_magnetic_submesh"
_SUPPORTED_DOMAIN_MESH_MODES = frozenset(
    {
        "generated_shared_domain_mesh",
        "explicit_shared_domain_mesh",
        _FROZEN_MAGNETIC_SUBMESH_MODE,
    }
)


def _resolve_per_geometry_mesh_strategies(
    geometries: list[Geometry],
    *,
    mesh_workflow: Mapping[str, object] | None,
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None,
    geometry_object_ids: Mapping[str, str] | None,
    default_options: MeshOptions,
    default_order: int,
) -> dict[str, dict[str, object]]:
    """Resolve effective per-geometry mesh strategy & sweep parameters for every geometry."""
    raw_per_geo = (
        mesh_workflow.get("per_geometry")
        if isinstance(mesh_workflow, Mapping)
        and isinstance(mesh_workflow.get("per_geometry"), list)
        else []
    )
    entry_by_key: dict[str, Mapping[str, object]] = {}
    for entry in raw_per_geo:
        if not isinstance(entry, Mapping):
            continue
        for key_field in ("geometry", "object_id", "geometry_name", "name"):
            raw_key = entry.get(key_field)
            if isinstance(raw_key, str) and raw_key.strip():
                entry_by_key[raw_key.strip()] = entry

    raw_mesh_options = (
        mesh_workflow.get("mesh_options")
        if isinstance(mesh_workflow, Mapping)
        and isinstance(mesh_workflow.get("mesh_options"), Mapping)
        else {}
    )
    global_strategy = (
        str(raw_mesh_options.get("mesh_strategy")).strip().lower()
        if isinstance(raw_mesh_options.get("mesh_strategy"), str)
        and str(raw_mesh_options.get("mesh_strategy")).strip()
        else (
            str(default_options.mesh_strategy).strip().lower()
            if default_options.mesh_strategy
            else "free_tetrahedral"
        )
    )

    resolved: dict[str, dict[str, object]] = {}
    for geom in geometries:
        matched_entry: Mapping[str, object] | None = None
        candidates = [geom.geometry_name, *_geometry_name_aliases(geom.geometry_name)]
        obj_id = (geometry_object_ids or {}).get(geom.geometry_name)
        if obj_id:
            candidates.append(str(obj_id))
        for cand in candidates:
            if cand in entry_by_key:
                matched_entry = entry_by_key[cand]
                break

        is_custom = (
            matched_entry is not None
            and str(matched_entry.get("mode", "")).strip().lower() != "inherit"
        )
        custom_entry: Mapping[str, object] = matched_entry if is_custom and matched_entry is not None else {}
        recipe = (per_object_recipes or {}).get(geom.geometry_name)

        recipe_strategy = getattr(recipe, "mesh_strategy", None) if recipe is not None else None
        entry_strategy = custom_entry.get("mesh_strategy")
        explicit_per_geometry = bool(
            (isinstance(recipe_strategy, str) and recipe_strategy.strip())
            or (isinstance(entry_strategy, str) and entry_strategy.strip())
        )
        raw_strategy = (
            recipe_strategy
            if isinstance(recipe_strategy, str) and recipe_strategy.strip()
            else (
                entry_strategy
                if isinstance(entry_strategy, str) and entry_strategy.strip()
                else global_strategy
            )
        )
        strategy = str(raw_strategy).strip().lower()

        def _pick(field_name: str, fallback: object) -> object:
            rval = getattr(recipe, field_name, None) if recipe is not None else None
            if rval is not None:
                return rval
            eval_ = custom_entry.get(field_name)
            if eval_ is not None:
                return eval_
            dval = getattr(default_options, field_name, None)
            if dval is not None:
                return dval
            return fallback

        raw_order = custom_entry.get("order")
        entry_order = int(raw_order) if isinstance(raw_order, (int, np.integer)) else int(default_order)
        resolved[geom.geometry_name] = {
            "mesh_strategy": strategy,
            "explicit_per_geometry": explicit_per_geometry,
            "through_thickness_elements": _pick("through_thickness_elements", None),
            "through_thickness_distribution": _pick("through_thickness_distribution", "fixed"),
            "through_thickness_element_ratio": _pick("through_thickness_element_ratio", 1.0),
            "through_thickness_symmetric": bool(_pick("through_thickness_symmetric", False)),
            "sweep_direction": _pick("sweep_direction", "auto"),
            "sweep_face_meshing": _pick("sweep_face_meshing", None),
            "order": entry_order,
        }
    return resolved


def _validate_shared_mesh_assembly_policy(
    assembly_policy: SharedMeshAssemblyPolicy | None,
) -> SharedMeshAssemblyPolicy:
    """Validate that an assembly policy has a real shared-domain lowering.

    The public policy record intentionally remains available for round-trip
    compatibility, but the current generator only realizes its canonical
    conforming defaults.  Silently accepting a custom factor would make the
    resulting mesh indistinguishable from a mesh built with another policy.
    Reject custom values before any geometry import, Gmsh invocation, cache
    lookup or artifact publication.
    """

    effective = (
        SharedMeshAssemblyPolicy()
        if assembly_policy is None
        else assembly_policy
    )
    if not isinstance(effective, SharedMeshAssemblyPolicy):
        raise TypeError(
            "assembly_policy must be a SharedMeshAssemblyPolicy or None"
        )
    canonical = SharedMeshAssemblyPolicy()
    if effective != canonical:
        raise ValueError(
            "shared_mesh_assembly_policy_unsupported: non-default assembly "
            "policy fields have no validated shared-domain lowering; use the "
            "canonical conforming defaults or omit assembly_policy"
        )
    return effective


def _reject_anonymous_import_fallback(geometries: Sequence[Geometry], error: Exception) -> None:
    """Imported components must retain their exact source-surface owners."""
    if len(geometries) <= 1:
        return
    for geometry in geometries:
        if _imported_source(geometry) is not None:
            raise StlTopologyError(
                'Cannot fall back to concatenated STL: exact imported '
                'source-component ownership would be lost'
            ) from error


@dataclass(frozen=True, slots=True)
class FrozenMagneticSubmeshPayload:
    mesh: MeshData
    region_markers: list[dict[str, object]]
    interface_facet_ordinals: np.ndarray
    magnetic_submesh_signatures: list[dict[str, object]]


def _select_csr_items(
    types: np.ndarray,
    offsets: np.ndarray,
    nodes: np.ndarray,
    ordinals: np.ndarray,
    *,
    node_remap: dict[int, int] | None = None,
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    selected_types = np.asarray(types[ordinals], dtype=np.str_)
    selected_offsets = [0]
    selected_nodes: list[int] = []
    for ordinal in ordinals:
        start = int(offsets[int(ordinal)])
        stop = int(offsets[int(ordinal) + 1])
        for node in nodes[start:stop]:
            node_id = int(node)
            selected_nodes.append(
                node_remap[node_id] if node_remap is not None else node_id
            )
        selected_offsets.append(len(selected_nodes))
    return (
        selected_types,
        np.asarray(selected_offsets, dtype=np.int64),
        np.asarray(selected_nodes, dtype=np.int32),
    )


def _domain_mesh_mode_from_workflow(mesh_workflow: Mapping[str, object] | None) -> str | None:
    if not isinstance(mesh_workflow, Mapping):
        return None
    mode = mesh_workflow.get("domain_mesh_mode")
    if mode is None:
        return None
    return str(mode).strip() or None


def _coerce_frozen_submesh_region_markers(raw: object) -> list[dict[str, object]]:
    if not isinstance(raw, list) or not raw:
        raise ValueError(
            "frozen_magnetic_submesh_source requires a non-empty region_markers list"
        )
    region_markers: list[dict[str, object]] = []
    seen_markers: set[int] = set()
    seen_names: set[str] = set()
    for index, entry in enumerate(raw):
        if not isinstance(entry, Mapping):
            raise ValueError(
                f"frozen_magnetic_submesh_source.region_markers[{index}] must be a mapping"
            )
        geometry_name = entry.get("geometry_name")
        marker = entry.get("marker")
        if not isinstance(geometry_name, str) or not geometry_name.strip():
            raise ValueError(
                f"frozen_magnetic_submesh_source.region_markers[{index}].geometry_name "
                "must be a non-empty string"
            )
        if not isinstance(marker, (int, np.integer)) or int(marker) <= 0:
            raise ValueError(
                f"frozen_magnetic_submesh_source.region_markers[{index}].marker "
                "must be a positive integer"
            )
        marker_int = int(marker)
        name = geometry_name.strip()
        if marker_int in seen_markers:
            raise ValueError(
                f"frozen_magnetic_submesh_source.region_markers duplicates marker {marker_int}"
            )
        if name in seen_names:
            raise ValueError(
                f"frozen_magnetic_submesh_source.region_markers duplicates geometry_name {name!r}"
            )
        seen_markers.add(marker_int)
        seen_names.add(name)
        region_markers.append({"geometry_name": name, "marker": marker_int})
    return region_markers


def _load_frozen_magnetic_submesh_source(raw_source: object) -> FrozenMagneticSubmeshPayload:
    if not isinstance(raw_source, Mapping):
        raise ValueError(
            "frozen_magnetic_submesh_source must be a mapping with mesh_source and region_markers"
        )
    mesh_source = raw_source.get("mesh_source")
    if not isinstance(mesh_source, str) or not mesh_source.strip():
        raise ValueError("frozen_magnetic_submesh_source.mesh_source must be a non-empty path")
    mesh = MeshData.load(Path(mesh_source).expanduser())
    mesh.validate_strict(require_positive_orientation=True)
    region_markers = _coerce_frozen_submesh_region_markers(raw_source.get("region_markers"))
    available_markers = {int(marker) for marker in np.unique(mesh.element_markers)}
    for entry in region_markers:
        marker = int(entry["marker"])
        if marker not in available_markers:
            raise ValueError(
                "frozen_magnetic_submesh_source.region_markers references marker "
                f"{marker}, but the frozen mesh element_markers are {sorted(available_markers)}"
            )
    report_path = Path(f"{Path(mesh_source).expanduser()}.report.json")
    if report_path.is_file():
        expected = _load_frozen_magnetic_submesh_invariants_report(report_path)
        candidate = _frozen_magnetic_submesh_invariants(mesh, region_markers)
        _assert_frozen_magnetic_submesh_invariants(
            expected,
            candidate,
            context=str(report_path),
        )
    interface_facet_ordinals = np.arange(mesh.n_boundary_faces, dtype=np.int64)
    if interface_facet_ordinals.size == 0:
        raise ValueError(
            "frozen_magnetic_submesh_source mesh must expose magnetic interface facets"
        )
    return FrozenMagneticSubmeshPayload(
        mesh=mesh,
        region_markers=region_markers,
        interface_facet_ordinals=interface_facet_ordinals,
        magnetic_submesh_signatures=_magnetic_submesh_signatures(mesh, region_markers),
    )


def _extract_frozen_magnetic_submesh(
    shared_mesh: MeshData,
    region_markers: list[dict[str, object]],
    *,
    geometry_name: str,
) -> FrozenMagneticSubmeshPayload:
    marker_entry = next(
        (
            entry
            for entry in region_markers
            if str(entry.get("geometry_name", "")).strip() == geometry_name
        ),
        None,
    )
    if marker_entry is None:
        raise ValueError(f"no region marker found for frozen magnetic geometry {geometry_name!r}")
    marker = marker_entry.get("marker")
    if not isinstance(marker, (int, np.integer)):
        raise ValueError(f"region marker for {geometry_name!r} must be an integer")
    marker_int = int(marker)
    magnetic_element_mask = np.asarray(shared_mesh.element_markers, dtype=np.uint32) == marker_int
    if not np.any(magnetic_element_mask):
        raise ValueError(f"shared mesh contains no elements for magnetic marker {marker_int}")

    magnetic_ordinals = np.flatnonzero(magnetic_element_mask).astype(np.int64)
    used_nodes = np.unique(
        np.concatenate(
            [shared_mesh.cell_node_ids(int(index)) for index in magnetic_ordinals]
        )
    )
    node_remap = {int(node_id): index for index, node_id in enumerate(used_nodes)}
    cell_types, cell_offsets, cell_nodes = _select_csr_items(
        shared_mesh.cell_types,
        shared_mesh.cell_offsets,
        shared_mesh.cell_nodes,
        magnetic_ordinals,
        node_remap=node_remap,
    )

    interface_ordinals: list[int] = []
    for facet_ordinal, boundary_marker in enumerate(shared_mesh.boundary_markers):
        if int(boundary_marker) != 10:
            continue
        face = shared_mesh.facet_node_ids(facet_ordinal)
        if all(int(node_id) in node_remap for node_id in face):
            interface_ordinals.append(facet_ordinal)
    if not interface_ordinals:
        raise ValueError(
            f"shared mesh exposes no boundary/interface facets for magnetic marker {marker_int}"
        )
    selected_interface_ordinals = np.asarray(interface_ordinals, dtype=np.int64)
    facet_types, facet_offsets, facet_nodes = _select_csr_items(
        shared_mesh.facet_types,
        shared_mesh.facet_offsets,
        shared_mesh.facet_nodes,
        selected_interface_ordinals,
        node_remap=node_remap,
    )

    frozen_mesh = MeshData(
        nodes=np.asarray(shared_mesh.nodes[used_nodes], dtype=np.float64),
        quadratic_geometry=(
            shared_mesh.quadratic_geometry.subset(
                cell_nodes.reshape(-1, 4), parent_vertices=used_nodes,
            ) if shared_mesh.quadratic_geometry is not None else None
        ),
        vertex_identity=(
            {
                **shared_mesh.vertex_identity,
                "vertex_ids": [
                    shared_mesh.vertex_identity["vertex_ids"][int(index)]
                    for index in used_nodes
                ],
            }
            if shared_mesh.vertex_identity is not None else None
        ),
        cell_types=cell_types,
        cell_offsets=cell_offsets,
        cell_nodes=cell_nodes,
        cell_global_ordinals=shared_mesh.cell_global_ordinals[magnetic_ordinals],
        element_markers=np.full(len(magnetic_ordinals), marker_int, dtype=np.uint32),
        facet_types=facet_types,
        facet_roles=shared_mesh.facet_roles[selected_interface_ordinals],
        facet_offsets=facet_offsets,
        facet_nodes=facet_nodes,
        boundary_markers=np.full(len(interface_ordinals), 10, dtype=np.int32),
        facet_global_ordinals=shared_mesh.facet_global_ordinals[selected_interface_ordinals],
        periodic_boundary_pairs=[
            dict(pair) for pair in shared_mesh.periodic_boundary_pairs
        ],
        periodic_node_pairs=_remap_periodic_node_pairs_by_used_nodes(
            shared_mesh.periodic_node_pairs,
            node_remap,
        ),
    )
    frozen_region_markers = [{"geometry_name": geometry_name, "marker": marker_int}]
    return FrozenMagneticSubmeshPayload(
        mesh=frozen_mesh,
        region_markers=frozen_region_markers,
        interface_facet_ordinals=np.arange(
            frozen_mesh.n_boundary_faces,
            dtype=np.int64,
        ),
        magnetic_submesh_signatures=_magnetic_submesh_signatures(
            frozen_mesh,
            frozen_region_markers,
        ),
    )


def _quantized_coordinate_key(
    coordinate: np.ndarray,
    *,
    coordinate_quantization_m: float = 1.0e-12,
) -> tuple[int, int, int]:
    return tuple(
        int(value)
        for value in np.round(np.asarray(coordinate, dtype=np.float64) / coordinate_quantization_m)
    )


def _remap_periodic_node_pairs(
    pairs: list[dict[str, object]],
    node_map: np.ndarray,
) -> list[dict[str, object]]:
    remapped: list[dict[str, object]] = []
    for pair in pairs:
        node_a = int(pair.get("node_a", -1))
        node_b = int(pair.get("node_b", -1))
        if node_a < 0 or node_a >= node_map.size or node_b < 0 or node_b >= node_map.size:
            raise ValueError("air mesh periodic_node_pairs contain invalid node indices")
        next_pair = dict(pair)
        next_pair["node_a"] = int(node_map[node_a])
        next_pair["node_b"] = int(node_map[node_b])
        if next_pair["node_a"] != next_pair["node_b"]:
            remapped.append(next_pair)
    return remapped


def _remap_periodic_node_pairs_by_used_nodes(
    pairs: list[dict[str, object]],
    node_remap: dict[int, int],
) -> list[dict[str, object]]:
    remapped: list[dict[str, object]] = []
    for pair in pairs:
        node_a = int(pair.get("node_a", -1))
        node_b = int(pair.get("node_b", -1))
        if node_a not in node_remap or node_b not in node_remap:
            continue
        next_pair = dict(pair)
        next_pair["node_a"] = int(node_remap[node_a])
        next_pair["node_b"] = int(node_remap[node_b])
        if next_pair["node_a"] != next_pair["node_b"]:
            remapped.append(next_pair)
    return remapped


def _merge_frozen_magnetic_submesh_with_air_mesh(
    frozen: FrozenMagneticSubmeshPayload,
    air_mesh: MeshData,
    *,
    coordinate_quantization_m: float = 1.0e-12,
) -> MeshData:
    magnetic_mesh = frozen.mesh
    frozen_nodes = np.asarray(magnetic_mesh.nodes, dtype=np.float64)
    merged_nodes: list[np.ndarray] = [np.array(node, copy=True) for node in frozen_nodes]
    coordinate_to_nodes: dict[tuple[int, int, int], list[int]] = {}
    for index, node in enumerate(frozen_nodes):
        key = _quantized_coordinate_key(
            node, coordinate_quantization_m=coordinate_quantization_m,
        )
        coordinate_to_nodes.setdefault(key, []).append(index)
    air_node_map = np.empty(air_mesh.n_nodes, dtype=np.int32)
    for index, node in enumerate(np.asarray(air_mesh.nodes, dtype=np.float64)):
        key = _quantized_coordinate_key(
            node,
            coordinate_quantization_m=coordinate_quantization_m,
        )
        candidates = coordinate_to_nodes.get(key)
        if candidates is None:
            merged_index = len(merged_nodes)
            coordinate_to_nodes[key] = [merged_index]
            merged_nodes.append(np.array(node, copy=True))
        elif len(candidates) == 1:
            merged_index = candidates[0]
        else:
            exact_matches = [
                candidate for candidate in candidates
                if np.array_equal(node, merged_nodes[candidate])
            ]
            if len(exact_matches) != 1:
                raise ValueError(
                    f"ambiguous frozen magnetic node match for air node {index}"
                )
            merged_index = exact_matches[0]
        air_node_map[index] = int(merged_index)

    remapped_air_cell_nodes = air_node_map[air_mesh.cell_nodes]
    merged_cell_types = np.concatenate([magnetic_mesh.cell_types, air_mesh.cell_types])
    merged_cell_nodes = np.concatenate([magnetic_mesh.cell_nodes, remapped_air_cell_nodes])
    merged_cell_offsets = np.concatenate(
        [
            magnetic_mesh.cell_offsets,
            air_mesh.cell_offsets[1:] + len(magnetic_mesh.cell_nodes),
        ]
    )
    merged_element_markers = np.concatenate(
        [
            np.asarray(magnetic_mesh.element_markers, dtype=np.uint32),
            np.zeros(air_mesh.n_elements, dtype=np.uint32),
        ]
    )
    interface_face_keys = {
        tuple(sorted(int(node) for node in magnetic_mesh.facet_node_ids(int(ordinal))))
        for ordinal in frozen.interface_facet_ordinals
    }
    facet_types: list[str] = []
    facet_roles: list[str] = []
    facet_offsets = [0]
    facet_nodes: list[int] = []
    boundary_markers: list[int] = []
    for ordinal, marker in enumerate(air_mesh.boundary_markers):
        remapped_face = air_node_map[air_mesh.facet_node_ids(ordinal)]
        if tuple(sorted(int(node) for node in remapped_face)) in interface_face_keys:
            continue
        facet_types.append(str(air_mesh.facet_types[ordinal]))
        facet_roles.append(str(air_mesh.facet_roles[ordinal]))
        facet_nodes.extend(int(node) for node in remapped_face)
        facet_offsets.append(len(facet_nodes))
        boundary_markers.append(int(marker))

    # Preserve the shared magnetic-air interface as an explicit certified
    # boundary role.  It is not an exterior air face, but the planner needs
    # the physical interface marker to prove role disjointness and coverage.
    for ordinal in frozen.interface_facet_ordinals:
        facet_types.append(str(magnetic_mesh.facet_types[int(ordinal)]))
        facet_roles.append("material_interface")
        facet_nodes.extend(
            int(node) for node in magnetic_mesh.facet_node_ids(int(ordinal))
        )
        facet_offsets.append(len(facet_nodes))
        boundary_markers.append(10)

    periodic_boundary_pairs = [dict(pair) for pair in air_mesh.periodic_boundary_pairs]
    if not periodic_boundary_pairs:
        periodic_boundary_pairs = [
            dict(pair) for pair in magnetic_mesh.periodic_boundary_pairs
        ]
    periodic_node_pairs = [
        dict(pair) for pair in magnetic_mesh.periodic_node_pairs
    ]
    periodic_node_pairs.extend(
        _remap_periodic_node_pairs(
            air_mesh.periodic_node_pairs,
            air_node_map,
        )
    )

    return MeshData(
        nodes=np.asarray(merged_nodes, dtype=np.float64),
        quadratic_geometry=(
            join_quadratic_geometry(
                merged_nodes, merged_cell_nodes.reshape(-1, 4),
                magnetic_mesh.quadratic_geometry, air_mesh.quadratic_geometry, air_node_map,
            ) if (magnetic_mesh.quadratic_geometry is not None
                  or air_mesh.quadratic_geometry is not None) else None
        ),
        cell_types=merged_cell_types,
        cell_offsets=merged_cell_offsets,
        cell_nodes=merged_cell_nodes,
        element_markers=merged_element_markers.astype(np.uint32, copy=False),
        facet_types=facet_types,
        facet_roles=facet_roles,
        facet_offsets=facet_offsets,
        facet_nodes=facet_nodes,
        boundary_markers=np.asarray(boundary_markers, dtype=np.uint32),
        cell_global_ordinals=np.arange(len(merged_cell_types), dtype=np.int64),
        facet_global_ordinals=np.arange(len(facet_types), dtype=np.int64),
        periodic_boundary_pairs=periodic_boundary_pairs,
        periodic_node_pairs=periodic_node_pairs,
    )


def _write_frozen_boundary_ascii_stl(mesh: MeshData, path: Path) -> Path:
    """Export the closed cell exterior without mutating the frozen artifact.

    Published facets may be an unoriented subset of physical interfaces, with
    periodic cuts omitted. They cannot define this temporary closed solid.
    """
    owners: dict[tuple[int, ...], tuple[tuple[int, ...], int] | None] = {}
    for ordinal, family in enumerate(mesh.cell_types):
        cell = mesh.cell_node_ids(ordinal)
        for local_face in _MIXED_CELL_LOCAL_FACETS[str(family)]:
            face = tuple(int(cell[index]) for index in local_face)
            key = tuple(sorted(face))
            if key in owners:
                if owners[key] is None:
                    raise ValueError("frozen magnetic mesh has a nonmanifold cell face")
                owners[key] = None
            else:
                owners[key] = (face, ordinal)

    triangles: list[np.ndarray] = []
    for owner in owners.values():
        if owner is None:
            continue
        face, ordinal = owner
        ids = np.asarray(face, dtype=np.int32)
        cell_center = mesh.nodes[mesh.cell_node_ids(ordinal)].mean(axis=0)
        candidates = [ids] if len(ids) == 3 else [ids[[0,1,2]], ids[[0,2,3]]]
        for triangle in candidates:
            vertices = np.asarray(mesh.nodes[triangle], dtype=np.float64)
            normal = np.cross(vertices[1]-vertices[0], vertices[2]-vertices[0])
            if not np.all(np.isfinite(normal)) or float(np.linalg.norm(normal)) == 0.0:
                raise ValueError("frozen magnetic mesh has a degenerate exterior triangle")
            if float(np.dot(normal, cell_center-vertices.mean(axis=0))) > 0.0:
                triangle = triangle[[0,2,1]]
            triangles.append(triangle)
    if not triangles:
        raise ValueError("frozen magnetic mesh has no closed exterior surface")

    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="ascii") as handle:
        handle.write("solid frozen_magnetic_boundary\n")
        for face in triangles:
            v0, v1, v2 = np.asarray(mesh.nodes[face], dtype=np.float64)
            normal = np.cross(v1 - v0, v2 - v0)
            normal = normal / float(np.linalg.norm(normal))
            handle.write(
                f"  facet normal {normal[0]:.17g} {normal[1]:.17g} {normal[2]:.17g}\n"
            )
            handle.write("    outer loop\n")
            for vertex in (v0, v1, v2):
                handle.write(
                    f"      vertex {vertex[0]:.17g} {vertex[1]:.17g} {vertex[2]:.17g}\n"
                )
            handle.write("    endloop\n")
            handle.write("  endfacet\n")
        handle.write("endsolid frozen_magnetic_boundary\n")
    return path


def _airbox_with_clearance_for_frozen_surface(
    airbox: AirboxOptions,
    frozen_mesh: MeshData,
) -> AirboxOptions:
    if airbox.size is None or airbox.center is None or frozen_mesh.nodes.size == 0:
        return airbox

    size = np.asarray(airbox.size, dtype=np.float64)
    center = np.asarray(airbox.center, dtype=np.float64)
    air_min = center - size / 2.0
    air_max = center + size / 2.0
    frozen_nodes = np.asarray(frozen_mesh.nodes, dtype=np.float64)
    frozen_min = np.min(frozen_nodes, axis=0)
    frozen_max = np.max(frozen_nodes, axis=0)
    clearance = max(1.0e-12, float(np.max(size)) * 1.0e-6)

    adjusted = size.copy()
    for axis in range(3):
        touches_min = abs(float(frozen_min[axis] - air_min[axis])) <= clearance
        touches_max = abs(float(frozen_max[axis] - air_max[axis])) <= clearance
        if touches_min or touches_max:
            adjusted[axis] += 2.0 * clearance

    if np.array_equal(adjusted, size):
        return airbox
    return _dc_replace(airbox, size=tuple(float(value) for value in adjusted))


def _points_inside_tetra_mesh(points: np.ndarray, mesh: MeshData) -> np.ndarray:
    points = np.asarray(points, dtype=np.float64)
    inside = np.zeros(points.shape[0], dtype=bool)
    if points.size == 0 or mesh.n_elements == 0:
        return inside

    nodes = np.asarray(mesh.nodes, dtype=np.float64)
    elements = np.asarray(mesh.elements, dtype=np.int32)
    barycentric_tol = 1.0e-9
    spatial_tol = max(1.0e-15, float(np.max(np.ptp(nodes, axis=0))) * 1.0e-10)

    for element in elements:
        tetra = nodes[element]
        bbox_min = np.min(tetra, axis=0) - spatial_tol
        bbox_max = np.max(tetra, axis=0) + spatial_tol
        candidates = np.nonzero(
            (~inside)
            & np.all(points >= bbox_min.reshape(1, 3), axis=1)
            & np.all(points <= bbox_max.reshape(1, 3), axis=1)
        )[0]
        if candidates.size == 0:
            continue
        matrix = np.column_stack(
            (
                tetra[1] - tetra[0],
                tetra[2] - tetra[0],
                tetra[3] - tetra[0],
            )
        )
        try:
            inverse = np.linalg.inv(matrix)
        except np.linalg.LinAlgError:
            continue
        bary = (points[candidates] - tetra[0].reshape(1, 3)) @ inverse.T
        candidate_inside = (
            np.all(bary >= -barycentric_tol, axis=1)
            & (np.sum(bary, axis=1) <= 1.0 + barycentric_tol)
        )
        inside[candidates[candidate_inside]] = True
    return inside


def _points_strictly_inside_tetra_mesh(points: np.ndarray, mesh: MeshData) -> np.ndarray:
    points = np.asarray(points, dtype=np.float64)
    inside = np.zeros(points.shape[0], dtype=bool)
    if points.size == 0 or mesh.n_elements == 0:
        return inside

    nodes = np.asarray(mesh.nodes, dtype=np.float64)
    elements = np.asarray(mesh.elements, dtype=np.int32)
    barycentric_tol = 1.0e-9
    spatial_tol = max(1.0e-15, float(np.max(np.ptp(nodes, axis=0))) * 1.0e-10)

    for element in elements:
        tetra = nodes[element]
        bbox_min = np.min(tetra, axis=0) + spatial_tol
        bbox_max = np.max(tetra, axis=0) - spatial_tol
        candidates = np.nonzero(
            (~inside)
            & np.all(points > bbox_min.reshape(1, 3), axis=1)
            & np.all(points < bbox_max.reshape(1, 3), axis=1)
        )[0]
        if candidates.size == 0:
            continue
        matrix = np.column_stack(
            (
                tetra[1] - tetra[0],
                tetra[2] - tetra[0],
                tetra[3] - tetra[0],
            )
        )
        try:
            inverse = np.linalg.inv(matrix)
        except np.linalg.LinAlgError:
            continue
        bary = (points[candidates] - tetra[0].reshape(1, 3)) @ inverse.T
        candidate_inside = (
            np.all(bary > barycentric_tol, axis=1)
            & (np.sum(bary, axis=1) < 1.0 - barycentric_tol)
        )
        inside[candidates[candidate_inside]] = True
    return inside


def _air_element_mask_outside_frozen_magnetic_submesh(
    generated: MeshData,
    frozen: FrozenMagneticSubmeshPayload,
) -> np.ndarray:
    marker_mask = np.asarray(generated.element_markers, dtype=np.uint32) == 0
    if not np.any(marker_mask):
        return marker_mask
    elements = np.asarray(generated.elements, dtype=np.int32)
    element_nodes = np.asarray(generated.nodes, dtype=np.float64)[elements]
    centroids = np.mean(element_nodes, axis=1)
    inside_frozen = _points_inside_tetra_mesh(centroids[marker_mask], frozen.mesh)
    strictly_inside_vertex = _points_strictly_inside_tetra_mesh(
        element_nodes[marker_mask].reshape(-1, 3),
        frozen.mesh,
    ).reshape(-1, 4)
    keep = marker_mask.copy()
    keep[np.nonzero(marker_mask)[0][inside_frozen | np.any(strictly_inside_vertex, axis=1)]] = False
    return keep


def _boundary_faces_markers_and_roles_for_kept_elements(
    mesh: MeshData,
    element_mask: np.ndarray,
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    elements = np.asarray(mesh.elements, dtype=np.int32)[np.asarray(element_mask, dtype=bool)]
    if elements.size == 0 or mesh.boundary_faces.size == 0:
        return (
            np.empty((0, 3), dtype=np.int32),
            np.empty((0,), dtype=np.uint32),
            np.empty((0,), dtype=np.str_),
        )
    kept_faces: set[tuple[int, int, int]] = set()
    for a, b, c, d in elements:
        kept_faces.add(tuple(sorted((int(a), int(b), int(c)))))
        kept_faces.add(tuple(sorted((int(a), int(b), int(d)))))
        kept_faces.add(tuple(sorted((int(a), int(c), int(d)))))
        kept_faces.add(tuple(sorted((int(b), int(c), int(d)))))
    boundary_keep = np.asarray(
        [
            tuple(sorted(int(node_id) for node_id in face)) in kept_faces
            for face in np.asarray(mesh.boundary_faces, dtype=np.int32)
        ],
        dtype=bool,
    )
    facet_roles = np.asarray(mesh.facet_roles, dtype=np.str_)
    kept_roles = (
        facet_roles[boundary_keep]
        if facet_roles.shape[0] == boundary_keep.shape[0]
        else np.asarray(["exterior"] * int(np.count_nonzero(boundary_keep)), dtype=np.str_)
    )
    return (
        np.asarray(mesh.boundary_faces[boundary_keep], dtype=np.int32),
        np.asarray(mesh.boundary_markers[boundary_keep], dtype=np.uint32),
        kept_roles,
    )


def _boundary_faces_for_kept_elements(
    mesh: MeshData,
    element_mask: np.ndarray,
) -> tuple[np.ndarray, np.ndarray]:
    boundary_faces, boundary_markers, _ = _boundary_faces_markers_and_roles_for_kept_elements(
        mesh, element_mask
    )
    return boundary_faces, boundary_markers


def _validate_domain_mesh_workflow(
    mesh_workflow: Mapping[str, object] | None,
) -> FrozenMagneticSubmeshPayload | None:
    mode = _domain_mesh_mode_from_workflow(mesh_workflow)
    if mode is None:
        return None
    if mode not in _SUPPORTED_DOMAIN_MESH_MODES:
        supported = ", ".join(sorted(_SUPPORTED_DOMAIN_MESH_MODES))
        raise ValueError(f"unknown domain_mesh_mode '{mode}'; expected one of: {supported}")
    if mode != _FROZEN_MAGNETIC_SUBMESH_MODE:
        return None
    assert isinstance(mesh_workflow, Mapping)
    if not mesh_workflow.get("frozen_magnetic_submesh_source"):
        raise ValueError(
            "generated_frozen_magnetic_submesh requires frozen_magnetic_submesh_source "
            "so the magnetic MeshData and region markers cannot be silently regenerated"
        )
    return _load_frozen_magnetic_submesh_source(
        mesh_workflow.get("frozen_magnetic_submesh_source")
    )


def _validate_declared_mesh_operations(
    mesh_workflow: Mapping[str, object] | None,
) -> None:
    """Reject authored operations that have no realized shared-mesh executor.

    A validated shell recipe has its own executor. For ordinary builders,
    accepting other operation records would silently turn
    ``refine``, ``smooth`` or ``optimize`` into no-ops, so fail closed before any
    mesh or artifact is created.
    """
    if not isinstance(mesh_workflow, Mapping):
        return

    declared: list[tuple[str, str]] = []

    def collect(raw: object, scope: str) -> None:
        if raw is None:
            return
        if not isinstance(raw, list):
            raise ValueError(
                f"mesh operation executor unavailable: operations for scope {scope!r} "
                "must be a list"
            )
        for index, entry in enumerate(raw):
            if not isinstance(entry, Mapping):
                raise ValueError(
                    "mesh operation executor unavailable: operation entry "
                    f"{scope!r}[{index}] must be an object"
                )
            kind = entry.get("kind")
            if not isinstance(kind, str) or not kind.strip():
                raise ValueError(
                    "mesh operation executor unavailable: operation kind must be a non-empty string"
                )
            entry_scope = entry.get("geometry")
            declared.append(
                (
                    str(entry_scope).strip()
                    if isinstance(entry_scope, str) and entry_scope.strip()
                    else scope,
                    kind.strip(),
                )
            )

    collect(mesh_workflow.get("operations"), "global")
    collect(
        mesh_workflow.get("default_mesh", {}).get("operations")
        if isinstance(mesh_workflow.get("default_mesh"), Mapping)
        else None,
        "global",
    )
    raw_per_geometry = mesh_workflow.get("per_geometry")
    if isinstance(raw_per_geometry, list):
        for entry in raw_per_geometry:
            if not isinstance(entry, Mapping):
                continue
            scope = str(entry.get("geometry") or "<unknown>")
            collect(entry.get("operations"), scope)
    elif raw_per_geometry is not None:
        raise ValueError(
            "mesh operation executor unavailable: per_geometry must be a list"
        )

    if declared:
        scope, kind = declared[0]
        raise ValueError(
            "mesh operation executor unavailable: "
            f"kind={kind!r} scope={scope!r}; shared-domain realization has no "
            "validated executor for authored operations"
        )


def _validate_per_object_recipe_operations(
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None,
) -> None:
    """Reject operation sequences authored directly on object recipes."""
    if not isinstance(per_object_recipes, Mapping):
        return

    for geometry_name, recipe in per_object_recipes.items():
        operations = getattr(recipe, "operations", None)
        if operations is None:
            continue
        if not isinstance(operations, list):
            raise ValueError(
                "mesh operation executor unavailable: operations for scope "
                f"{geometry_name!r} must be a list"
            )
        for index, operation in enumerate(operations):
            kind = (
                operation.get("kind")
                if isinstance(operation, Mapping)
                else getattr(operation, "kind", None)
            )
            if not isinstance(kind, str) or not kind.strip():
                raise ValueError(
                    "mesh operation executor unavailable: operation kind for "
                    f"scope {geometry_name!r}[{index}] must be a non-empty string"
                )
            raise ValueError(
                "mesh operation executor unavailable: "
                f"kind={kind.strip()!r} scope={str(geometry_name).strip()!r}; "
                "shared-domain realization has no validated executor for authored operations"
            )


def _frozen_magnetic_submesh_air_mesh_source(
    mesh_workflow: Mapping[str, object] | None,
) -> str | None:
    if not isinstance(mesh_workflow, Mapping):
        return None
    raw_source = mesh_workflow.get("frozen_magnetic_submesh_source")
    if not isinstance(raw_source, Mapping):
        return None
    air_mesh_source = raw_source.get("air_mesh_source")
    if not isinstance(air_mesh_source, str) or not air_mesh_source.strip():
        return None
    return air_mesh_source.strip()


def _generate_air_mesh_for_frozen_magnetic_submesh(
    *,
    frozen: FrozenMagneticSubmeshPayload,
    geometries: list[Geometry],
    hints: FEM,
    airbox: AirboxOptions,
    mesh_workflow: Mapping[str, object] | None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None,
    object_regions: list[dict[str, object]] | None,
) -> MeshData:
    del per_object_recipes, object_regions
    with tempfile.TemporaryDirectory(prefix="fullmag-frozen-air-mesh-") as tmp_dir:
        frozen_surface_path = Path(tmp_dir) / "frozen_magnetic_boundary.stl"
        _write_frozen_boundary_ascii_stl(frozen.mesh, frozen_surface_path)
        mesh_options = _mesh_options_from_runtime_metadata(
            mesh_workflow,
            geometries=geometries,
            default_hmax=_shared_domain_size_field_default_hmax(hints, airbox),
            bounds_by_name=None,
            include_size_fields=False,
        )
        generated = generate_mesh_from_file(
            frozen_surface_path,
            hmax=float(hints.hmax),
            order=int(hints.order),
            airbox=_airbox_with_clearance_for_frozen_surface(airbox, frozen.mesh),
            options=mesh_options,
            provisional_interface_markers={10},
        )
    air_mask = _air_element_mask_outside_frozen_magnetic_submesh(generated, frozen)
    if not np.any(air_mask):
        raise ValueError(
            "generated_frozen_magnetic_submesh air generator produced no air tetrahedra"
        )
    boundary_faces, boundary_markers = _boundary_faces_for_kept_elements(generated, air_mask)
    kept_air_nodes = {
        int(node_id)
        for node_id in np.asarray(generated.elements[air_mask], dtype=np.int32).reshape(-1)
    }
    periodic_node_pairs = _remap_periodic_node_pairs_by_used_nodes(
        generated.periodic_node_pairs,
        {node_id: node_id for node_id in kept_air_nodes},
    )
    retained_pair_ids = {str(pair.get("pair_id")) for pair in periodic_node_pairs}
    return MeshData.from_legacy_tet4(
        nodes=np.asarray(generated.nodes, dtype=np.float64),
        elements=np.asarray(generated.elements[air_mask], dtype=np.int32),
        quadratic_geometry=(
            generated.quadratic_geometry.subset(generated.elements[air_mask])
            if generated.quadratic_geometry is not None else None
        ),
        element_markers=np.zeros(int(np.count_nonzero(air_mask)), dtype=np.int32),
        boundary_faces=boundary_faces,
        boundary_markers=boundary_markers,
        periodic_boundary_pairs=[
            dict(pair)
            for pair in generated.periodic_boundary_pairs
            if str(pair.get("pair_id")) in retained_pair_ids
        ],
        periodic_node_pairs=periodic_node_pairs,
        quality=generated.quality,
        per_domain_quality=generated.per_domain_quality,
    )


def _drop_degenerate_tetrahedra(
    mesh: MeshData,
    *,
    context: str,
    fallbacks_triggered: list[str],
) -> MeshData:
    if mesh.n_elements == 0:
        return mesh
    tetra_ordinals = np.flatnonzero(mesh.cell_types == "tet4")
    if tetra_ordinals.size == 0:
        mesh.validate_strict(require_positive_orientation=True)
        return mesh
    tetra_nodes = np.asarray(
        [mesh.cell_node_ids(int(index)) for index in tetra_ordinals],
        dtype=np.int32,
    )
    p0 = mesh.nodes[tetra_nodes[:, 0]]
    p1 = mesh.nodes[tetra_nodes[:, 1]]
    p2 = mesh.nodes[tetra_nodes[:, 2]]
    p3 = mesh.nodes[tetra_nodes[:, 3]]
    volumes = (
        np.linalg.det(np.stack([p1 - p0, p2 - p0, p3 - p0], axis=2))
        / 6.0
    )
    bbox = np.ptp(mesh.nodes, axis=0) if mesh.nodes.size else np.zeros(3, dtype=np.float64)
    scale = float(np.max(bbox))
    eps = max(
        np.finfo(np.float64).tiny,
        (scale if scale > 0.0 else 1.0) ** 3 * 1e-18,
    )
    keep_tetrahedra = np.abs(volumes) > eps
    removed = int(np.count_nonzero(~keep_tetrahedra))
    if removed == 0:
        if tetra_ordinals.size != mesh.n_elements:
            mesh.validate_strict(require_positive_orientation=True)
        return mesh
    if tetra_ordinals.size != mesh.n_elements:
        raise ValueError(
            "tetrahedral degenerate-cell cleanup is unavailable for mixed topology; "
            f"found {removed} degenerate tet4 cells"
        )
    keep = keep_tetrahedra
    if removed == mesh.n_elements:
        raise ValueError(f"{context} produced only degenerate tetrahedra")
    kept_elements = mesh.elements[keep]
    kept_markers = mesh.element_markers[keep]
    recertified_quality: MeshQualityReport | None = None
    recertified_per_domain_quality: dict[int, MeshQualityReport] | None = None
    # A topology mutation invalidates every pre-cleanup element-indexed quality
    # summary. Recertify exact Gmsh-equivalent tet4 quality metrics on the kept
    # cells rather than publishing stale counts or silently dropping quality;
    # fail closed with MeshQualityUnavailableError if recertification fails.
    if mesh.quality is not None or mesh.per_domain_quality:
        has_non_gmsh_domain = bool(
            mesh.per_domain_quality
            and any(
                getattr(report, "quality_source", None) != "gmsh"
                for report in mesh.per_domain_quality.values()
            )
        )
        if has_non_gmsh_domain or (
            mesh.quality is not None
            and getattr(mesh.quality, "quality_source", None) != "gmsh"
        ):
            raise MeshQualityUnavailableError(
                context=context,
                old_element_count=mesh.n_elements,
                new_element_count=mesh.n_elements - removed,
            )
        try:
            recomputed_quality, recomputed_per_domain = recertify_tet4_quality_reports(
                mesh.nodes,
                kept_elements,
                kept_markers,
                source_quality=mesh.quality,
                keep_mask=keep,
            )
        except ValueError as exc:
            raise MeshQualityUnavailableError(
                context=context,
                old_element_count=mesh.n_elements,
                new_element_count=mesh.n_elements - removed,
            ) from exc
        if mesh.quality is not None:
            recertified_quality = recomputed_quality
        if mesh.per_domain_quality:
            recertified_per_domain_quality = recomputed_per_domain
    marker = "shared_domain_degenerate_tetra_cleanup"
    if marker not in fallbacks_triggered:
        fallbacks_triggered.append(marker)
    quality_note = (
        " and recertified tet4 quality metrics"
        if recertified_quality is not None or recertified_per_domain_quality is not None
        else ""
    )
    emit_progress(
        f"{context}: removed {removed} degenerate tetrahedra below strict volume threshold"
        f"{quality_note}"
    )
    boundary_faces, boundary_markers, boundary_roles = (
        _boundary_faces_markers_and_roles_for_kept_elements(mesh, keep)
    )
    cleaned = MeshData.from_legacy_tet4(
        nodes=mesh.nodes,
        vertex_identity=mesh.vertex_identity,
        elements=kept_elements,
        quadratic_geometry=(
            mesh.quadratic_geometry.subset(kept_elements)
            if mesh.quadratic_geometry is not None else None
        ),
        element_markers=kept_markers,
        boundary_faces=boundary_faces,
        boundary_markers=boundary_markers,
        facet_roles=boundary_roles,
        periodic_boundary_pairs=mesh.periodic_boundary_pairs,
        periodic_node_pairs=mesh.periodic_node_pairs,
        quality=recertified_quality,
        per_domain_quality=recertified_per_domain_quality,
    )
    cleaned.validate_strict(
        require_positive_orientation=bool(np.all(volumes[keep] > 0.0)),
        eps_volume=eps,
    )
    return cleaned


def _conformal_occ_degenerate_retry(
    options: MeshOptions,
    attempted_algorithms: set[int],
) -> tuple[int, str, str] | None:
    algorithm_3d = int(options.algorithm_3d)
    if options.has_active_local_rules and {ALGO_3D_DELAUNAY, ALGO_3D_HXT} <= attempted_algorithms:
        return None
    if int(algorithm_3d) == ALGO_3D_HXT:
        if ALGO_3D_DELAUNAY in attempted_algorithms:
            return (
                ALGO_3D_FRONTAL,
                "Conformal OCC mesh: HXT produced a degenerate thin-film tetra "
                "after Delaunay was already attempted; retrying with Frontal",
                "conformal_occ_hxt_degenerate_retry_frontal",
            )
        return (
            ALGO_3D_DELAUNAY,
            "Conformal OCC mesh: HXT produced a degenerate thin-film tetra; "
            "retrying with Delaunay",
            "conformal_occ_hxt_degenerate_retry_delaunay",
        )
    if int(algorithm_3d) == ALGO_3D_DELAUNAY:
        if options.size_fields and ALGO_3D_HXT not in attempted_algorithms:
            return (
                ALGO_3D_HXT,
                "Conformal OCC mesh: Delaunay produced a degenerate thin-film tetra "
                "with active size fields; retrying with HXT",
                "conformal_occ_delaunay_degenerate_retry_hxt",
            )
        return (
            ALGO_3D_FRONTAL,
            "Conformal OCC mesh: Delaunay produced a degenerate thin-film tetra; "
            "retrying with Frontal",
            "conformal_occ_delaunay_degenerate_retry_frontal",
        )
    return None


def _execution_mesh_volume_epsilon(mesh: MeshData) -> float:
    """Return the strict volume threshold used by the Rust mesh contract.

    The native validator scales its absolute tetra-volume threshold from the
    largest domain span.  Running the same check before publishing a Python
    generated mesh keeps OCC retry decisions consistent with execution-time
    validation instead of accepting a locally non-degenerate sliver.  The P1 RF geometry
    routine also guards against absolute determinants at or below 1e-30 in SI units.
    """
    if mesh.nodes.size == 0:
        return 1.0e-18
    bbox_scale = float(np.max(np.ptp(mesh.nodes, axis=0)))
    scale = bbox_scale if bbox_scale > 0.0 else 1.0
    return max(
        np.finfo(np.float64).tiny,
        scale**3 * 1.0e-18,
        RF_P1_VOLUME_FLOOR_M3,
    )


_MESH_FAILURE_CONTEXT_LIMIT = 1200


def _bounded_mesh_exception_summary(label: str, exc: Exception) -> str:
    try:
        message = str(exc).strip()
    except Exception as formatting_error:  # pragma: no cover - defensive diagnostic path
        message = f"<message unavailable: {type(formatting_error).__name__}>"
    summary = f"{label}: {type(exc).__name__}: {message}"
    if len(summary) > _MESH_FAILURE_CONTEXT_LIMIT:
        summary = summary[: _MESH_FAILURE_CONTEXT_LIMIT - 3] + "..."
    return summary


def _retain_mesh_fallback_failures(
    final_error: Exception,
    *,
    primary_error: Exception,
    component_fallback_error: Exception | None,
) -> None:
    """Attach bounded earlier failure evidence without replacing the final error."""
    failures = [
        _bounded_mesh_exception_summary("primary mesh/quality failure", primary_error)
    ]
    if component_fallback_error is not None:
        failures.append(
            _bounded_mesh_exception_summary(
                "component-aware STL fallback failure",
                component_fallback_error,
            )
        )

    add_note = getattr(final_error, "add_note", None)
    if callable(add_note):
        for failure in failures:
            add_note(failure)
        return

    # Python 3.10 needs an explicit carrier: OSError formats errno/strerror/
    # filename independently of args, which must retain their structured form.
    final_error._fullmag_mesh_fallback_notes = tuple(failures)
    if not isinstance(final_error, OSError):
        original_message = str(final_error)
        final_error.args = (original_message + "\n" + "\n".join(failures),)


def _mesh_build_failure_text(exc: Exception) -> str:
    """Return the existing error text plus bounded notes for failure events."""
    message = str(exc)
    notes = getattr(exc, "__notes__", ())
    if not notes:
        notes = getattr(exc, "_fullmag_mesh_fallback_notes", ())
    if not isinstance(notes, (list, tuple)):
        return message
    context_prefixes = (
        "primary mesh/quality failure:",
        "component-aware STL fallback failure:",
    )
    rendered_notes = [
        str(note)[:_MESH_FAILURE_CONTEXT_LIMIT]
        for note in notes
        if isinstance(note, str)
        and note.startswith(context_prefixes)
        and note not in message
    ][-2:]
    if not rendered_notes:
        return message
    return message + "\n" + "\n".join(rendered_notes)


def _conformal_occ_algorithm_name(algorithm_3d: int) -> str:
    return {
        ALGO_3D_DELAUNAY: "Delaunay",
        ALGO_3D_FRONTAL: "Frontal",
        ALGO_3D_HXT: "HXT",
    }.get(int(algorithm_3d), f"algorithm_3d={int(algorithm_3d)}")


def _surface_trimesh_kwargs_from_mesh_options(opts: MeshOptions) -> dict[str, object]:
    return {
        "through_thickness_elements": opts.through_thickness_elements,
        "through_thickness_distribution": opts.through_thickness_distribution,
        "through_thickness_element_ratio": opts.through_thickness_element_ratio,
        "through_thickness_symmetric": opts.through_thickness_symmetric,
    }


def _surface_trimesh_kwargs_for_geometry(
    geometry: Geometry,
    base_kwargs: Mapping[str, object],
    mesh_workflow: Mapping[str, object] | None,
    *,
    owner_geometry_names: Sequence[str] | None = None,
) -> dict[str, object]:
    kwargs = dict(base_kwargs)
    owner_names, alias_candidates, current_geometries = _geometry_owner_alias_index(
        [geometry],
        owner_geometry_names,
    )
    geometry_owner = _resolve_geometry_owner_name(
        geometry.geometry_name,
        owner_names=owner_names,
        alias_candidates=alias_candidates,
    )
    if geometry_owner is None or geometry_owner not in current_geometries:
        raise ValueError(
            "mesh_geometry_owner_binding_missing: "
            f"current geometry='{geometry.geometry_name}' has no owner"
        )
    overrides = _resolve_per_geometry_overrides(
        mesh_workflow.get("per_geometry")
        if isinstance(mesh_workflow, Mapping)
        else None,
        geometries=[geometry],
        owner_geometry_names=owner_geometry_names,
        missing_error_code="mesh_geometry_owner_binding_missing",
    )
    entry = overrides.get(geometry_owner)
    if isinstance(entry, Mapping):
        surface_hmax = _coerce_positive_float(
            entry.get("surface_maximum_element_size")
            or entry.get("surface_hmax")
        )
        if surface_hmax is not None:
            kwargs["surface_maximum_element_size"] = surface_hmax
    return kwargs


def _sanitize_surface_mesh_for_stl_export(surface: object) -> object:
    mesh = surface.copy() if hasattr(surface, "copy") else surface
    if hasattr(mesh, "remove_unreferenced_vertices"):
        mesh.remove_unreferenced_vertices()
    if hasattr(mesh, "merge_vertices"):
        mesh.merge_vertices(digits_vertex=15)

    faces = getattr(mesh, "faces", None)
    if faces is None:
        return mesh
    face_array = np.asarray(faces)
    if face_array.ndim != 2 or face_array.shape[1] < 3 or face_array.shape[0] == 0:
        return mesh

    triangle_faces = face_array[:, :3]
    nondegenerate = np.array(
        [len(set(int(node) for node in face)) == 3 for face in triangle_faces],
        dtype=bool,
    )
    if np.any(nondegenerate):
        canonical = np.sort(triangle_faces[nondegenerate], axis=1)
        _, unique_offsets = np.unique(canonical, axis=0, return_index=True)
        nondegenerate_indices = np.flatnonzero(nondegenerate)
        keep_indices = nondegenerate_indices[np.sort(unique_offsets)]
    else:
        keep_indices = np.asarray([], dtype=np.int64)

    if keep_indices.shape[0] != face_array.shape[0]:
        if hasattr(mesh, "update_faces"):
            mesh.update_faces(keep_indices)
        else:
            mesh.faces = face_array[keep_indices]
        if hasattr(mesh, "remove_unreferenced_vertices"):
            mesh.remove_unreferenced_vertices()

    return mesh


def _export_surface_for_gmsh(surface: Any, destination: Path) -> None:
    """Export a surface in the ASCII STL form accepted by the Gmsh bridge."""
    surface.export(destination, file_type="stl_ascii")


def _surface_preview_to_mesh_data(preview: dict[str, object]) -> MeshData:
    nodes = np.asarray(preview.get("nodes", []), dtype=np.float64)
    if nodes.ndim != 2 or nodes.shape[1] != 3:
        raise ValueError("surface preview nodes must have shape (N, 3)")
    return MeshData(
        nodes=nodes,
        cell_types=preview.get("cell_types", []),
        cell_offsets=preview.get("cell_offsets", [0]),
        cell_nodes=preview.get("cell_nodes", []),
        element_markers=np.zeros((0,), dtype=np.int32),
        facet_types=preview.get("facet_types", []),
        facet_roles=preview.get("facet_roles", []),
        facet_offsets=preview.get("facet_offsets", [0]),
        facet_nodes=preview.get("facet_nodes", []),
        boundary_markers=np.ones(
            (len(preview.get("facet_types", [])),),
            dtype=np.int32,
        ),
        cell_global_ordinals=np.arange(len(preview.get("cell_types", [])), dtype=np.int64),
        facet_global_ordinals=np.arange(len(preview.get("facet_types", [])), dtype=np.int64),
    )


class _GeometryOrderDefault(Enum):
    FROM_HINTS = "from_hints"


_GeometryOrderInput = GeometryOrder | _GeometryOrderDefault


def _asset_geometry_request(
    hints: FEM, order: _GeometryOrderInput,
) -> tuple[_GeometryOrderInput, dict[str, GeometryOrder]]:
    """Reconcile FEM hints and the optional keyword before meshing.

    An omitted order preserves legacy generator calls and any saved coordinate
    map. Explicit linear uses the same generator defaults but rejects saved
    quadratic maps. A supplied keyword must be a valid order, including when
    the hints already specify one.
    """
    if isinstance(order, _GeometryOrderDefault):
        if hints.geometry_order is None:
            return order, {}
        order = hints.geometry_order
    options = geometry_order_options(order)
    if hints.geometry_order is not None and order != hints.geometry_order:
        raise ValueError(
            f"geometry_order={order!r} conflicts with FEM.geometry_order={hints.geometry_order!r}"
        )
    return order, options


def _check_linear_geometry(mesh: MeshData, order: _GeometryOrderInput) -> None:
    if order == "linear" and mesh.quadratic_geometry is not None:
        raise ValueError("Mesh geometry conflicts with fem_geometry_order='linear'")


def realize_fem_mesh_asset(
    geometry: Geometry,
    hints: FEM,
    *,
    geometry_order: _GeometryOrderInput = _GeometryOrderDefault.FROM_HINTS,
    study_universe: Mapping[str, object] | None = None,
    mesh_workflow: Mapping[str, object] | None = None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None = None,
    _owner_geometry_names: Sequence[str] | None = None,
    object_id: str | None = None,
    _coincident_closure: object | None = None,
) -> MeshData:
    """Resolve a FEM mesh asset from either a prebuilt mesh or geometry source.

    The effective ``hmax`` and ``order`` are determined by
    :func:`resolve_object_preview_target` which implements the standard
    precedence chain: recipe > per_geometry > default_mesh > FEM.

    If supplied, ``geometry_order`` must agree with any ``FEM.geometry_order``.
    With neither set, retain legacy generator defaults and saved coordinates.
    """
    if study_universe is not None:
        # This API is the standalone object/surface preview path.  Accepting a
        # declared universe here would silently drop the airbox and produce a
        # mesh with a misleading solver-ready name.  The shared-domain entry
        # point is the only route allowed to consume study-universe metadata.
        raise ValueError(
            "fem_mesh_preview_ignores_study_universe: use "
            "realize_fem_domain_mesh_asset_from_components for a solver mesh "
            "with an airbox/study universe"
        )
    geometry_order, geometry_options = _asset_geometry_request(hints, geometry_order)
    _validate_per_object_recipe_operations(per_object_recipes)

    target = resolve_object_preview_target(
        geometry, hints,
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
        owner_geometry_names=_owner_geometry_names,
    )
    mesh_options = _mesh_options_from_runtime_metadata(
        mesh_workflow,
        geometries=[geometry],
        default_hmax=target.hmax,
        owner_geometry_names=_owner_geometry_names,
        per_object_recipes=per_object_recipes,
    )

    if _coincident_closure is not None:
        if geometry_options:
            raise ValueError(f"geometry_order={geometry_order!r} is unavailable for coincident cuts")
        if hints.mesh is not None or target.order != 1 or mesh_options.periodic_pair_ids:
            raise ValueError("coincident source requires generated nonperiodic P1 geometry mesh")
        from ._antenna_coincident_cut import realize_antenna_coincident_loop_mesh
        return realize_antenna_coincident_loop_mesh(
            _coincident_closure, geometry=geometry, object_id=object_id,
            hmax_m=target.hmax, mesh_options=mesh_options,
        )

    preview = build_surface_preview_payload(geometry)
    if preview is not None:
        emit_progress_event(
            {
                "kind": "fem_surface_preview",
                "geometry_name": geometry.geometry_name,
                "fem_mesh": preview,
                "is_preview": True,
                "message": (
                    f"Surface preview ready for '{geometry.geometry_name}': "
                    f"{len(preview['nodes'])} vertices, {len(preview['facet_types'])} faces"
                ),
            }
        )

    surface_only = (
        hints.mesh is None
        and isinstance(geometry, ImportedGeometry)
        and geometry.volume == "surface"
    )
    if surface_only:
        if preview is None:
            raise ValueError(
                f"ImportedGeometry(volume='surface') for '{geometry.geometry_name}' "
                "requires a readable surface source preview. "
                "Currently this preview path is supported for STL-backed imports."
            )
        raise ValueError(
            f"ImportedGeometry(volume='surface') for '{geometry.geometry_name}' is a "
            "surface_preview_mesh with solver_eligible=False. The FEM solver requires "
            "tetrahedral volume elements; use volume='full' for executable meshing."
        )

    if hints.mesh is not None:
        emit_progress(f"Resolving FEM mesh from source '{hints.mesh}'")
        mesh = generate_mesh_from_file(
            hints.mesh, hmax=target.hmax, order=target.order, **geometry_options,
        )
    else:
        emit_progress(
            f"Generating FEM mesh from geometry '{geometry.geometry_name}' "
            f"with maximum_element_size={target.hmax:.4e} (source={target.source})"
        )
        mesh = generate_mesh(
            geometry,
            hmax=target.hmax,
            order=target.order,
            options=mesh_options,
            object_id=object_id,
            **geometry_options,
        )

    _check_linear_geometry(mesh, geometry_order)
    if mesh.n_elements == 0:
        raise ValueError(
            f"FEM mesh for '{geometry.geometry_name}' contains 0 tetrahedral elements. "
            "The geometry surface may not be watertight or manifold. "
            "Try repairing the STL in a mesh tool like MeshLab or reducing hmax."
        )

    return mesh


def _split_outer_translation(
    geometry: Geometry,
) -> tuple[Geometry, tuple[float, float, float]]:
    translation = np.zeros(3, dtype=np.float64)
    current: Geometry = geometry
    while isinstance(current, Translate):
        translation += np.asarray(current.offset, dtype=np.float64)
        current = current.geometry
    return current, (float(translation[0]), float(translation[1]), float(translation[2]))


def _optional_vec3(
    value: object,
) -> tuple[float, float, float] | None:
    if value is None:
        return None
    if isinstance(value, np.ndarray):
        array = np.asarray(value, dtype=np.float64)
    else:
        try:
            array = np.asarray(tuple(value), dtype=np.float64)  # type: ignore[arg-type]
        except TypeError:
            return None
    if array.shape != (3,) or np.any(~np.isfinite(array)):
        return None
    return (float(array[0]), float(array[1]), float(array[2]))


def _cells_from_size(
    size: tuple[float, float, float],
    cell_size: tuple[float, float, float],
) -> tuple[int, int, int]:
    return tuple(
        max(1, int(math.ceil(size[axis] / cell_size[axis] - 1e-12)))
        for axis in range(3)
    )


def _expand_mask_to_domain(
    tight: VoxelMaskData,
    *,
    domain_origin: tuple[float, float, float],
    domain_cells: tuple[int, int, int],
) -> VoxelMaskData:
    cell = np.asarray(tight.cell_size, dtype=np.float64)
    tight_origin = np.asarray(tight.origin, dtype=np.float64)
    domain_origin_vec = np.asarray(domain_origin, dtype=np.float64)
    tight_cells_xyz = np.asarray((tight.shape[2], tight.shape[1], tight.shape[0]), dtype=int)
    domain_cells_xyz = np.asarray(domain_cells, dtype=int)

    delta = (tight_origin - domain_origin_vec) / cell
    start_xyz = np.rint(delta).astype(int)
    if np.any(start_xyz < 0) or np.any(start_xyz + tight_cells_xyz > domain_cells_xyz):
        raise ValueError(
            "study universe is smaller than the realized FDM geometry extent; "
            "increase the universe size or switch back to auto mode"
        )
    actual_origin = tight_origin - start_xyz.astype(np.float64) * cell

    target = np.zeros(
        (int(domain_cells_xyz[2]), int(domain_cells_xyz[1]), int(domain_cells_xyz[0])),
        dtype=np.bool_,
    )
    sx, sy, sz = int(start_xyz[0]), int(start_xyz[1]), int(start_xyz[2])
    nx, ny, nz = int(tight_cells_xyz[0]), int(tight_cells_xyz[1]), int(tight_cells_xyz[2])
    target[sz : sz + nz, sy : sy + ny, sx : sx + nx] = tight.mask
    return VoxelMaskData(
        mask=target,
        cell_size=tight.cell_size,
        origin=(float(actual_origin[0]), float(actual_origin[1]), float(actual_origin[2])),
    )


def _apply_study_universe_to_fdm_asset(
    tight: VoxelMaskData,
    *,
    translation: tuple[float, float, float],
    study_universe: Mapping[str, object] | None,
) -> VoxelMaskData:
    # ``voxelize_geometry`` operates in the base object's frame after the
    # outer ``Translate`` chain has been peeled off.  The returned asset,
    # however, is consumed in the Cartesian/domain frame.  Keep the
    # translation in the origin before expanding into a manually declared
    # airbox; shifting the airbox origin by the opposite amount would leave
    # the active mask at the un-translated location.
    translation_vec = np.asarray(translation, dtype=np.float64)
    translated = VoxelMaskData(
        mask=tight.mask,
        cell_size=tight.cell_size,
        origin=tuple(
            float(tight.origin[axis] + translation_vec[axis])
            for axis in range(3)
        ),
    )
    if not study_universe:
        return translated

    mode = study_universe.get("mode")
    resolved_mode = str(mode) if isinstance(mode, str) else "auto"
    padding = _optional_vec3(study_universe.get("padding")) or (0.0, 0.0, 0.0)
    cell = translated.cell_size
    tight_cells = (translated.shape[2], translated.shape[1], translated.shape[0])
    tight_size = tuple(float(tight_cells[axis] * cell[axis]) for axis in range(3))

    if resolved_mode == "manual":
        declared_size = _optional_vec3(study_universe.get("size"))
        if declared_size is None:
            return tight
        center = _optional_vec3(study_universe.get("center")) or (0.0, 0.0, 0.0)
        domain_cells = _cells_from_size(declared_size, cell)
        realized_size = tuple(float(domain_cells[axis] * cell[axis]) for axis in range(3))
        domain_origin = tuple(
            float(center[axis] - realized_size[axis] * 0.5)
            for axis in range(3)
        )
        return _expand_mask_to_domain(
            translated,
            domain_origin=domain_origin,
            domain_cells=domain_cells,
        )

    if any(component > 0.0 for component in padding):
        tight_center = tuple(
            float(translated.origin[axis] + tight_size[axis] * 0.5)
            for axis in range(3)
        )
        padded_size = tuple(
            float(tight_size[axis] + 2.0 * padding[axis])
            for axis in range(3)
        )
        domain_cells = _cells_from_size(padded_size, cell)
        realized_size = tuple(float(domain_cells[axis] * cell[axis]) for axis in range(3))
        domain_origin = tuple(
            float(tight_center[axis] - realized_size[axis] * 0.5)
            for axis in range(3)
        )
        return _expand_mask_to_domain(
            translated,
            domain_origin=domain_origin,
            domain_cells=domain_cells,
        )

    return translated


def _validate_explicit_airbox_contains_geometry_bounds(
    geometries: list[Geometry],
    *,
    size: tuple[float, float, float],
    center: tuple[float, float, float],
) -> None:
    bounds = [
        geometry_bounds(geometry, source_root=None)
        for geometry in geometries
    ]
    valid_bounds = [item for item in bounds if item[0] is not None and item[1] is not None]
    if not valid_bounds:
        return

    object_min = np.asarray([item[0] for item in valid_bounds], dtype=np.float64).min(axis=0)
    object_max = np.asarray([item[1] for item in valid_bounds], dtype=np.float64).max(axis=0)
    airbox_center = np.asarray(center, dtype=np.float64)
    airbox_half_size = np.asarray(size, dtype=np.float64) * 0.5
    airbox_min = airbox_center - airbox_half_size
    airbox_max = airbox_center + airbox_half_size
    tolerance = max(float(np.max(np.abs(object_max - object_min))), float(np.max(np.abs(size))), 1.0) * 1e-12

    axis_names = ("x", "y", "z")
    for axis, axis_name in enumerate(axis_names):
        if object_min[axis] < airbox_min[axis] - tolerance or object_max[axis] > airbox_max[axis] + tolerance:
            raise ValueError(
                "study_universe.size does not contain geometry bounds on "
                f"axis {axis_name}: airbox "
                f"{_format_length_m(float(airbox_min[axis]))} -> {_format_length_m(float(airbox_max[axis]))}, "
                f"geometry {_format_length_m(float(object_min[axis]))} -> {_format_length_m(float(object_max[axis]))}; "
                "increase the airbox size or use padding"
            )


def _study_universe_airbox_options(
    geometries: list[Geometry],
    study_universe: Mapping[str, object] | None,
) -> AirboxOptions | None:
    if not study_universe:
        return None

    mode = study_universe.get("mode")
    resolved_mode = str(mode) if isinstance(mode, str) else "auto"
    declared_center = _optional_vec3(study_universe.get("center")) or (0.0, 0.0, 0.0)
    declared_size = _optional_vec3(study_universe.get("size"))
    airbox_hmax = study_universe.get("airbox_hmax")
    resolved_airbox_hmax = float(airbox_hmax) if airbox_hmax is not None else None
    airbox_hmin = study_universe.get("airbox_hmin")
    resolved_airbox_hmin = float(airbox_hmin) if airbox_hmin is not None else None
    resolved_airbox_growth_rate = _coerce_positive_float(study_universe.get("airbox_growth_rate"))
    if (
        resolved_airbox_growth_rate is not None
        and resolved_airbox_growth_rate <= 1.0
    ):
        raise ValueError(
            "study_universe.airbox_growth_rate must be greater than 1.0; "
            "use null to disable explicit grading"
        )
    # Note 0107: air-scoped feature controls are dimensionless.
    resolved_airbox_curvature_factor = study_universe.get("airbox_curvature_factor")
    resolved_airbox_narrow_region_resolution = study_universe.get(
        "airbox_narrow_region_resolution"
    )
    raw_airbox_grading = study_universe.get("airbox_grading")
    resolved_airbox_grading: str | None = None
    if isinstance(raw_airbox_grading, str) and raw_airbox_grading.strip():
        resolved_airbox_grading = raw_airbox_grading.strip().lower()
        if resolved_airbox_grading == "auto":
            resolved_airbox_grading = "geometric"
        if resolved_airbox_grading not in {"geometric", "linear"}:
            raise ValueError(
                "study_universe.airbox_grading must resolve to 'geometric' or 'linear'"
            )

    # Treat an explicit declared size as an authoritative airbox, even when the
    # builder currently marks the universe as "auto". The frontend/script
    # builder can preserve auto mode while still materializing a fixed box.
    if declared_size is not None:
        if resolved_mode in {"manual", "auto"}:
            _validate_explicit_airbox_contains_geometry_bounds(
                geometries,
                size=declared_size,
                center=declared_center,
            )
            return AirboxOptions(
                size=declared_size,
                center=declared_center,
                maximum_element_size=resolved_airbox_hmax,
                minimum_element_size=resolved_airbox_hmin,
                grading_ratio=(
                    float(resolved_airbox_growth_rate)
                    if resolved_airbox_growth_rate is not None
                    else _DEFAULT_AIRBOX_GROWTH_RATE
                ),
                grading_mode=resolved_airbox_grading or _DEFAULT_AIRBOX_GRADING,
                curvature_factor=resolved_airbox_curvature_factor,
                narrow_region_resolution=resolved_airbox_narrow_region_resolution,
            )
        return None

    padding = _optional_vec3(study_universe.get("padding")) or (0.0, 0.0, 0.0)
    if not any(component > 0.0 for component in padding):
        return None

    per_geometry_bounds = [
        geometry_bounds(geometry, source_root=None)
        for geometry in geometries
    ]
    valid_bounds = [bounds for bounds in per_geometry_bounds if bounds is not None]
    if not valid_bounds:
        return None

    mins = np.asarray([bounds[0] for bounds in valid_bounds], dtype=np.float64)
    maxs = np.asarray([bounds[1] for bounds in valid_bounds], dtype=np.float64)
    object_min = mins.min(axis=0)
    object_max = maxs.max(axis=0)
    size = tuple(
        float(object_max[axis] - object_min[axis] + 2.0 * padding[axis])
        for axis in range(3)
    )
    center = tuple(float(0.5 * (object_min[axis] + object_max[axis])) for axis in range(3))
    return AirboxOptions(
        size=size,
        center=center,
        maximum_element_size=resolved_airbox_hmax,
        minimum_element_size=resolved_airbox_hmin,
        grading_ratio=(
            float(resolved_airbox_growth_rate)
            if resolved_airbox_growth_rate is not None
            else _DEFAULT_AIRBOX_GROWTH_RATE
        ),
        grading_mode=resolved_airbox_grading or _DEFAULT_AIRBOX_GRADING,
        curvature_factor=resolved_airbox_curvature_factor,
        narrow_region_resolution=resolved_airbox_narrow_region_resolution,
    )


def _air_curvature_can_refine(airbox: AirboxOptions, geometries: Sequence[Geometry]) -> bool:
    """Return False only when no air curvature field can become active on these bodies.

    The builder samples the real surfaces. Before meshing, only flat boxes and
    circular cylinders are certain, so every other shape counts as curved.
    """
    factor, outer = airbox.curvature_factor, airbox.maximum_element_size
    if factor is None or outer is None or (airbox.minimum_element_size or 0.0) >= outer:
        return False
    for geometry in geometries:
        while isinstance(geometry, Translate):
            geometry = geometry.geometry
        if isinstance(geometry, Box):
            continue
        if isinstance(geometry, Cylinder) and factor * geometry.radius >= outer:
            continue
        return True
    return False


def _warn_if_air_cannot_grow(
    airbox: AirboxOptions, hmax: float, options: MeshOptions, geometries: Sequence[Geometry]
) -> None:
    """Warn when the growth rate changes nothing: the air is at its outer size at every interface."""
    from ._airbox_grading import _component_interface_size_targets

    # Without a maximum air size, Gmsh limits every element to hmax.
    outer = airbox.maximum_element_size or hmax
    inner = min(
        airbox.minimum_element_size or hmax,
        *_component_interface_size_targets(options).values(),
        outer,
    )
    # The narrow-gap field does not use the growth rate. The curvature field does.
    if inner < outer or _air_curvature_can_refine(airbox, geometries):
        return
    message = (
        f"the airbox growth rate {airbox.grading_ratio:g} has no effect, because the air mesh "
        "starts at its maximum size. Use a smaller minimum_element_size or a larger "
        "maximum_element_size in study.universe.mesh(...)"
    )
    # The CLI and the Control Room show progress lines, plain Python shows the warning.
    emit_progress(f"Gmsh: warning - {message}")
    warnings.warn(message, stacklevel=2)


def _rectangular_airbox_bounds_from_options(
    airbox: AirboxOptions | None,
    bounds_by_name: Mapping[str, tuple] | None,
) -> tuple[tuple[float, float, float], tuple[float, float, float]] | None:
    if airbox is None or str(airbox.shape).lower() != "bbox":
        return None
    if airbox.size is not None and airbox.center is not None:
        center = tuple(float(value) for value in airbox.center)
        size = tuple(float(value) for value in airbox.size)
        return (
            tuple(center[axis] - 0.5 * size[axis] for axis in range(3)),
            tuple(center[axis] + 0.5 * size[axis] for axis in range(3)),
        )
    if not bounds_by_name:
        return None
    valid_bounds = [
        bounds
        for bounds in bounds_by_name.values()
        if isinstance(bounds, tuple)
        and len(bounds) == 2
        and bounds[0] is not None
        and bounds[1] is not None
    ]
    if not valid_bounds:
        return None
    mins = np.asarray([bounds[0] for bounds in valid_bounds], dtype=np.float64)
    maxs = np.asarray([bounds[1] for bounds in valid_bounds], dtype=np.float64)
    object_min = mins.min(axis=0)
    object_max = maxs.max(axis=0)
    center = 0.5 * (object_min + object_max)
    size = (object_max - object_min) * float(airbox.padding_factor)
    return (
        tuple(float(center[axis] - 0.5 * size[axis]) for axis in range(3)),
        tuple(float(center[axis] + 0.5 * size[axis]) for axis in range(3)),
    )


# Numeric coercion and canonical geometry-owner resolution are imported from
# _mesh_targets (see top-of-file imports).

# _shared_domain_local_size_fields, _build_field_stack and layer builders,
# _resolve_per_object_mesh_options, _mesh_options_from_runtime_metadata
# are now imported from _size_field_plan (see top-of-file imports).

# Backward-compat alias for _shared_domain_local_size_fields:
_shared_domain_local_size_fields = _legacy_box_size_fields


def _contains_points_in_geometry(
    geometry: Geometry,
    points: np.ndarray,
) -> np.ndarray:
    if points.size == 0:
        return np.zeros((0,), dtype=np.bool_)

    if isinstance(geometry, Box):
        sx, sy, sz = geometry.size
        return (
            (np.abs(points[:, 0]) <= sx / 2.0)
            & (np.abs(points[:, 1]) <= sy / 2.0)
            & (np.abs(points[:, 2]) <= sz / 2.0)
        )
    if isinstance(geometry, Cylinder):
        radius = geometry.radius
        height = geometry.height
        axis = np.asarray(geometry.axis, dtype=np.float64)
        axial = points @ axis
        radial = points - axial.reshape(-1, 1) * axis.reshape(1, 3)
        return (
            np.einsum("ij,ij->i", radial, radial) <= radius * radius
        ) & (np.abs(axial) <= height / 2.0)
    if isinstance(geometry, Ellipsoid):
        rx, ry, rz = geometry.rx, geometry.ry, geometry.rz
        return (
            (points[:, 0] / rx) ** 2
            + (points[:, 1] / ry) ** 2
            + (points[:, 2] / rz) ** 2
            <= 1.0
        )
    if isinstance(geometry, Ellipse):
        rx, ry, height = geometry.rx, geometry.ry, geometry.height
        return (
            (points[:, 0] / rx) ** 2 + (points[:, 1] / ry) ** 2 <= 1.0
        ) & (np.abs(points[:, 2]) <= height / 2.0)
    if isinstance(geometry, Difference):
        return _contains_points_in_geometry(geometry.base, points) & ~_contains_points_in_geometry(
            geometry.tool,
            points,
        )
    if isinstance(geometry, Union):
        return _contains_points_in_geometry(geometry.a, points) | _contains_points_in_geometry(
            geometry.b,
            points,
        )
    if isinstance(geometry, Intersection):
        return _contains_points_in_geometry(
            geometry.a,
            points,
        ) & _contains_points_in_geometry(geometry.b, points)
    if isinstance(geometry, Translate):
        offset = np.asarray(geometry.offset, dtype=np.float64)
        return _contains_points_in_geometry(geometry.geometry, points - offset.reshape(1, 3))
    if isinstance(geometry, ImportedGeometry):
        trimesh = _import_trimesh()
        surface = _geometry_to_trimesh(geometry, trimesh)
        return np.asarray(surface.contains(points), dtype=np.bool_)
    raise TypeError(f"unsupported geometry type for point containment: {type(geometry)!r}")


def _bounds_center(
    bounds_min: tuple[float, float, float],
    bounds_max: tuple[float, float, float],
) -> np.ndarray:
    return 0.5 * (np.asarray(bounds_min, dtype=np.float64) + np.asarray(bounds_max, dtype=np.float64))


def _bounds_intersection_volume(
    left_min: tuple[float, float, float],
    left_max: tuple[float, float, float],
    right_min: tuple[float, float, float],
    right_max: tuple[float, float, float],
) -> float:
    overlap = np.minimum(np.asarray(left_max), np.asarray(right_max)) - np.maximum(
        np.asarray(left_min),
        np.asarray(right_min),
    )
    if np.any(overlap <= 0.0):
        return 0.0
    return float(np.prod(overlap))


class ComponentIdentityResolutionError(ValueError):
    """Fail-closed component/marker identity mapping error.

    Concatenated STL fallback has no authoritative Gmsh volume tags.  A bbox
    match is therefore allowed only when the best overlap is unique and
    positive; silently breaking ties can assign material parameters to the
    wrong object.
    """

    code = "component_identity_ambiguous"

    def __init__(self, message: str, *, geometry_names: tuple[str, ...] = ()) -> None:
        self.geometry_names = geometry_names
        super().__init__(f"{self.code} at /mesh/component_identity: {message}")


def _element_bounds_for_marker(
    mesh: MeshData,
    marker: int,
) -> tuple[tuple[float, float, float], tuple[float, float, float]] | None:
    mask = np.asarray(mesh.element_markers, dtype=np.uint32) == int(marker)
    if not np.any(mask):
        return None
    element_nodes = mesh.nodes[
        np.concatenate(
            [
                mesh.cell_node_ids(int(ordinal))
                for ordinal in np.flatnonzero(mask)
            ]
        )
    ]
    mins = element_nodes.min(axis=0)
    maxs = element_nodes.max(axis=0)
    return (
        (float(mins[0]), float(mins[1]), float(mins[2])),
        (float(maxs[0]), float(maxs[1]), float(maxs[2])),
    )


def _match_geometry_bounds_to_source_markers(
    geometries: list[Geometry],
    mesh: MeshData,
) -> dict[str, int] | None:
    geometry_bounds_by_name: dict[str, tuple[tuple[float, float, float], tuple[float, float, float]]] = {}
    for geometry in geometries:
        bounds_min, bounds_max = geometry_bounds(geometry)
        if bounds_min is None or bounds_max is None:
            return None
        geometry_bounds_by_name[geometry.geometry_name] = (bounds_min, bounds_max)

    marker_candidates = sorted(
        int(marker)
        for marker in np.unique(np.asarray(mesh.element_markers, dtype=np.uint32))
        if int(marker) > 0
    )
    if len(marker_candidates) < len(geometries):
        return None

    magnetic_markers = marker_candidates[: len(geometries)]
    source_bounds_by_marker: dict[int, tuple[tuple[float, float, float], tuple[float, float, float]]] = {}
    for marker in magnetic_markers:
        bounds = _element_bounds_for_marker(mesh, marker)
        if bounds is None:
            return None
        source_bounds_by_marker[marker] = bounds

    unmatched_geometry_names = {geometry.geometry_name for geometry in geometries}
    marker_mapping: dict[str, int] = {}
    for marker in magnetic_markers:
        source_min, source_max = source_bounds_by_marker[marker]
        scored: list[tuple[float, str]] = []
        for geometry_name in unmatched_geometry_names:
            geometry_min, geometry_max = geometry_bounds_by_name[geometry_name]
            intersection = _bounds_intersection_volume(
                source_min,
                source_max,
                geometry_min,
                geometry_max,
            )
            scored.append((float(intersection), geometry_name))
        scored.sort(key=lambda item: (-item[0], item[1]))
        if not scored or scored[0][0] <= 0.0:
            raise ComponentIdentityResolutionError(
                f"source marker {marker} has no positive bbox overlap with remaining geometries",
                geometry_names=tuple(sorted(unmatched_geometry_names)),
            )
        if len(scored) > 1 and math.isclose(
            scored[0][0], scored[1][0], rel_tol=1.0e-12, abs_tol=1.0e-300
        ):
            raise ComponentIdentityResolutionError(
                f"source marker {marker} has an ambiguous bbox-overlap tie between "
                f"{scored[0][1]!r} and {scored[1][1]!r}",
                geometry_names=(scored[0][1], scored[1][1]),
            )
        best_name = scored[0][1]
        marker_mapping[best_name] = marker
        unmatched_geometry_names.remove(best_name)

    if unmatched_geometry_names:
        return None
    return marker_mapping


def _count_nodes_for_element_mask(mesh: MeshData, element_mask: np.ndarray) -> int:
    return int(_node_indices_for_element_mask(mesh, element_mask).size)


def _node_indices_for_element_mask(mesh: MeshData, element_mask: np.ndarray) -> np.ndarray:
    normalized_mask = np.asarray(element_mask, dtype=np.bool_).reshape(-1)
    if normalized_mask.size != mesh.n_elements:
        raise ValueError(
            "element mask length must match the mesh element count"
        )
    if mesh.n_elements == 0 or not np.any(normalized_mask):
        return np.asarray([], dtype=np.int64)
    node_mask = np.repeat(
        normalized_mask,
        np.diff(np.asarray(mesh.cell_offsets, dtype=np.int64)),
    )
    return np.unique(np.asarray(mesh.cell_nodes)[node_mask])


def _format_length_m(value: float) -> str:
    abs_value = abs(float(value))
    if abs_value == 0.0:
        return "0 m"
    if abs_value >= 1e-3:
        return f"{value * 1e3:.3f} mm"
    if abs_value >= 1e-6:
        return f"{value * 1e6:.3f} um"
    if abs_value >= 1e-9:
        return f"{value * 1e9:.3f} nm"
    if abs_value >= 1e-12:
        return f"{value * 1e12:.3f} pm"
    return f"{value:.3e} m"


def _element_metric_summary_for_mask(
    mesh: MeshData,
    element_mask: np.ndarray,
) -> dict[str, Any] | None:
    if mesh.n_elements == 0 or not np.any(element_mask):
        return None
    if not np.all(mesh.cell_types == "tet4"):
        return None
    points = np.asarray(mesh.nodes[mesh.elements[element_mask]], dtype=np.float64)
    edge_pairs = ((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3))
    edge_lengths = [
        np.linalg.norm(points[:, start] - points[:, end], axis=1)
        for start, end in edge_pairs
    ]
    if not edge_lengths:
        return None
    edge_span = np.concatenate(edge_lengths)
    if edge_span.size == 0:
        return None
    if mesh.quadratic_geometry is not None:
        from ._gmsh_types import _tetra_signed_volumes

        volumes = _tetra_signed_volumes(mesh)[element_mask]
    else:
        p0 = points[:, 0]
        p1 = points[:, 1]
        p2 = points[:, 2]
        p3 = points[:, 3]
        triple = np.einsum("ij,ij->i", p1 - p0, np.cross(p2 - p0, p3 - p0))
        volumes = np.abs(triple) / 6.0
    positive_volumes = volumes[volumes > 0.0]
    if positive_volumes.size == 0:
        return {
            "edge_span": (float(np.min(edge_span)), float(np.max(edge_span))),
        }
    # Regular-tetra equivalent edge length: V = a^3 / (6 * sqrt(2))
    characteristic = np.cbrt(positive_volumes * 6.0 * math.sqrt(2.0))
    characteristic_min = float(np.min(characteristic))
    characteristic_max = float(np.max(characteristic))
    if characteristic_max > characteristic_min and not math.isclose(characteristic_min, characteristic_max):
        bin_edges = np.geomspace(
            characteristic_min,
            characteristic_max,
            num=_SIZE_DISTRIBUTION_HISTOGRAM_BINS + 1,
        )
        if np.all(np.diff(bin_edges) > 0.0):
            bin_counts, bin_edges = np.histogram(characteristic, bins=bin_edges)
            characteristic_bins = [
                (float(bin_edges[index]), float(bin_edges[index + 1]), int(count))
                for index, count in enumerate(bin_counts)
            ]
        else:
            characteristic_bins = [
                (characteristic_min, characteristic_max, int(characteristic.size))
            ]
    else:
        characteristic_bins = [
            (characteristic_min, characteristic_max, int(characteristic.size))
        ]
    return {
        "characteristic_size": (
            characteristic_min,
            characteristic_max,
        ),
        "characteristic_size_bins": characteristic_bins,
        "edge_span": (
            float(np.min(edge_span)),
            float(np.max(edge_span)),
        ),
    }


def _format_size_bins(bins: object) -> str | None:
    if not isinstance(bins, list) or not bins:
        return None
    formatted_bins: list[str] = []
    for item in bins:
        if not isinstance(item, tuple) or len(item) != 3:
            return None
        start, end, count = item
        if not isinstance(start, float) or not isinstance(end, float) or not isinstance(count, int):
            return None
        if math.isclose(start, end):
            formatted_bins.append(f"{_format_length_m(start)}: {count}")
        else:
            formatted_bins.append(f"{_format_length_m(start)}-{_format_length_m(end)}: {count}")
    return "; ".join(formatted_bins)


def _display_mesh_partition_name(name: str) -> str:
    if name.endswith("_geom") and len(name) > len("_geom"):
        return name[: -len("_geom")]
    return name


def _resolve_requested_partition_hmaxs(
    geometries: list[Geometry],
    hints: FEM,
    *,
    airbox: AirboxOptions | None,
    mesh_workflow: Mapping[str, object] | None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None,
) -> tuple[float | None, dict[str, float | None]]:
    """Backward-compatible wrapper — delegates to ``_mesh_targets``."""
    return _mesh_targets_resolve_partition_hmaxs(
        geometries, hints,
        airbox_hmax=float(airbox.maximum_element_size) if airbox is not None and airbox.maximum_element_size is not None else None,
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
    )


def _resolve_effective_shared_domain_targets(
    geometries: list[Geometry],
    hints: FEM,
    *,
    airbox: AirboxOptions | None,
    mesh_workflow: Mapping[str, object] | None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None,
) -> tuple[dict[str, float | None], dict[str, dict[str, float | int | str | None]]]:
    """Backward-compatible wrapper — delegates to ``resolve_shared_domain_targets``.

    Returns the legacy ``(airbox_dict, per_object_dict)`` format so existing
    callers continue working until they are migrated to the typed API.
    """
    resolved = resolve_shared_domain_targets(
        geometries, hints,
        airbox_hmax=float(airbox.maximum_element_size) if airbox is not None and airbox.maximum_element_size is not None else None,
        airbox_hmin=(
            _coerce_positive_float(getattr(airbox, "minimum_element_size", None))
            if airbox is not None and getattr(airbox, "minimum_element_size", None) is not None
            else None
        ),
        airbox_growth_rate=(
            float(getattr(airbox, "grading_ratio", None))
            if airbox is not None and getattr(airbox, "grading_ratio", None) is not None
            else None
        ),
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
    )
    effective_airbox_target: dict[str, float | None] = {
        "hmax": resolved.airbox.hmax,
        "hmin": resolved.airbox.hmin,
        "growth_rate": resolved.airbox.growth_rate,
    }
    effective_per_object_targets: dict[str, dict[str, float | int | str | None]] = {}
    for name, target in resolved.per_object.items():
        effective_per_object_targets[name] = {
            "marker": None,
            "hmax": target.hmax,
            "interface_hmax": target.interface_hmax,
            "interface_thickness": target.interface_thickness,
            "transition_distance": target.transition_distance,
            "transition_growth": target.transition_growth,
            "edge_hmax": target.edge_hmax,
            "edge_thickness": target.edge_thickness,
            "edge_transition_distance": target.edge_transition_distance,
            "corner_hmax": target.corner_hmax,
            "corner_extent": target.corner_extent,
            "corner_transition_distance": target.corner_transition_distance,
            "source": target.source,
        }
    return effective_airbox_target, effective_per_object_targets


def _shared_domain_size_field_default_hmax(hints: FEM, airbox: AirboxOptions | None) -> float:
    default_hmax = float(hints.hmax)
    if airbox is not None and airbox.maximum_element_size is not None:
        return max(default_hmax, float(airbox.maximum_element_size))
    return default_hmax


def _study_default_body_clamp_fields(
    geometries: list[Geometry],
    hints: FEM,
    *,
    size_field_default_hmax: float,
    per_object_recipes: Mapping[str, object] | None,
    existing_fields: Sequence[object],
    mesh_options: MeshOptions | None = None,
) -> list[dict[str, object]]:
    """Keep bodies on the study target when the air policy raised the background.

    The background size equals ``max(hints.hmax, airbox_hmax)`` so that air
    is not refined to the magnetic target. Bodies with an explicit per-object
    recipe or a workflow body field already carry their own clamp; every other
    body would otherwise be meshed at the air size although the build report
    records the study default as its target (docs/physics/0102: the air policy
    is never a magnetic clamp).
    """
    preset_scale = (
        mesh_size_preset_scale(mesh_options.size_preset)
        if mesh_options is not None and mesh_options.size_preset
        else 1.0
    )
    factor = (
        float(mesh_options.size_factor)
        if mesh_options is not None and mesh_options.size_factor > 0.0
        else 1.0
    )
    body_hmax = float(hints.hmax) * preset_scale * factor
    if not body_hmax < float(size_field_default_hmax):
        return []
    clamped_names = {
        str(field["params"].get("GeometryName"))
        for field in existing_fields
        if isinstance(field, Mapping)
        and field.get("kind") == "ComponentVolumeConstant"
        and isinstance(field.get("params"), Mapping)
    }
    recipe_names = set(per_object_recipes or ())
    return [
        {
            "kind": "ComponentVolumeConstant",
            "params": {
                "GeometryName": geometry.geometry_name,
                "VIn": body_hmax,
                "VOut": float(_NO_OP_FIELD_SIZE),
                "Source": "StudyDefaultBodyTarget",
            },
        }
        for geometry in geometries
        if geometry.geometry_name not in recipe_names
        and geometry.geometry_name not in clamped_names
    ]


def _emit_shared_domain_mesh_summary(
    mesh: MeshData,
    region_markers: list[dict[str, object]],
    *,
    requested_airbox_hmax: float | None = None,
    requested_hmax_by_geometry: Mapping[str, float | None] | None = None,
) -> None:
    emit_progress(
        "Total mesh: "
        f"{mesh.n_elements} "
        f"{'tetrahedra' if np.all(mesh.cell_types == 'tet4') else 'volume cells'}, "
        f"{mesh.nodes.shape[0]} nodes, {mesh.n_boundary_faces} boundary faces"
    )

    element_markers = np.asarray(mesh.element_markers, dtype=np.uint32)
    air_mask = element_markers == 0
    region_masks: list[tuple[str, str, np.ndarray]] = []
    for entry in region_markers:
        geometry_name = entry.get("geometry_name")
        marker = entry.get("marker")
        if not isinstance(geometry_name, str) or not isinstance(marker, int):
            continue
        part_label = _display_mesh_partition_name(geometry_name)
        region_masks.append((geometry_name, part_label, element_markers == int(marker)))
    if region_masks or np.any(air_mask):
        covered_count = int(np.count_nonzero(air_mask))
        for _geometry_name, _label, part_mask in region_masks:
            covered_count += int(np.count_nonzero(part_mask))
        emit_progress(
            "Mesh partition check: "
            f"{covered_count}/{mesh.n_elements} "
            f"{'tetrahedra' if np.all(mesh.cell_types == 'tet4') else 'volume cells'} covered by "
            "mutually exclusive region markers"
        )
    if np.any(air_mask):
        air_metrics = _element_metric_summary_for_mask(mesh, air_mask)
        air_size_suffix = ""
        parts: list[str] = []
        if requested_airbox_hmax is not None:
            parts.append(
                "requested maximum element size: "
                f"{_format_length_m(requested_airbox_hmax)}"
            )
        if air_metrics is not None:
            characteristic = air_metrics.get("characteristic_size")
            size_bins = _format_size_bins(air_metrics.get("characteristic_size_bins"))
            edge_span = air_metrics.get("edge_span")
            if characteristic is not None:
                parts.append(
                    "characteristic size: "
                    f"{_format_length_m(characteristic[0])} -> {_format_length_m(characteristic[1])}"
                )
            if size_bins is not None:
                parts.append(f"size bins: {size_bins}")
            if edge_span is not None:
                parts.append(
                    "edge span: "
                    f"{_format_length_m(edge_span[0])} -> {_format_length_m(edge_span[1])}"
                )
            if parts:
                air_size_suffix = ", " + ", ".join(parts)
        emit_progress(
            "Mesh part airbox: "
            f"{int(np.count_nonzero(air_mask))} "
            f"{'tetrahedra' if np.all(mesh.cell_types == 'tet4') else 'volume cells'}, "
            f"{_count_nodes_for_element_mask(mesh, air_mask)} nodes"
            f"{air_size_suffix}"
        )

    air_nodes = _node_indices_for_element_mask(mesh, air_mask)
    for geometry_name, part_label, part_mask in region_masks:
        part_metrics = _element_metric_summary_for_mask(mesh, part_mask)
        part_size_suffix = ""
        parts: list[str] = []
        requested_hmax = (
            requested_hmax_by_geometry.get(geometry_name)
            if requested_hmax_by_geometry is not None
            else None
        )
        if requested_hmax is not None:
            parts.append(
                "requested maximum element size: "
                f"{_format_length_m(requested_hmax)}"
            )
        if part_metrics is not None:
            characteristic = part_metrics.get("characteristic_size")
            size_bins = _format_size_bins(part_metrics.get("characteristic_size_bins"))
            edge_span = part_metrics.get("edge_span")
            if characteristic is not None:
                parts.append(
                    "characteristic size: "
                    f"{_format_length_m(characteristic[0])} -> {_format_length_m(characteristic[1])}"
                )
            if size_bins is not None:
                parts.append(f"size bins: {size_bins}")
            if edge_span is not None:
                parts.append(
                    "edge span: "
                    f"{_format_length_m(edge_span[0])} -> {_format_length_m(edge_span[1])}"
                )
            if parts:
                part_size_suffix = ", " + ", ".join(parts)
        emit_progress(
            f"Mesh part {part_label}: "
            f"{int(np.count_nonzero(part_mask))} "
            f"{'tetrahedra' if np.all(mesh.cell_types == 'tet4') else 'volume cells'}, "
            f"{_count_nodes_for_element_mask(mesh, part_mask)} nodes"
            f"{part_size_suffix}"
        )
        if np.any(air_mask):
            part_nodes = _node_indices_for_element_mask(mesh, part_mask)
            shared_nodes = np.intersect1d(air_nodes, part_nodes, assume_unique=True)
            part_only_nodes = np.setdiff1d(part_nodes, air_nodes, assume_unique=True)
            air_only_nodes = np.setdiff1d(air_nodes, part_nodes, assume_unique=True)
            emit_progress(
                f"Mesh node sharing {part_label}: "
                f"shared_with_airbox={int(shared_nodes.size)}, "
                f"object_only={int(part_only_nodes.size)}, "
                f"airbox_only={int(air_only_nodes.size)}"
            )


def _magnetic_submesh_signatures(
    mesh: MeshData,
    region_markers: list[dict[str, object]],
) -> list[dict[str, object]]:
    if not np.all(mesh.cell_types == "tet4"):
        return []
    edge_pairs = np.asarray(
        [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
        dtype=np.int64,
    )
    elements = np.asarray(mesh.elements, dtype=np.int64)
    element_markers = np.asarray(mesh.element_markers, dtype=np.uint32)
    nodes = np.asarray(mesh.nodes, dtype=np.float64)
    signatures: list[dict[str, object]] = []
    for marker_entry in region_markers:
        geometry_name = marker_entry.get("geometry_name")
        marker = marker_entry.get("marker")
        if not isinstance(geometry_name, str) or not isinstance(marker, (int, np.integer)):
            continue
        magnetic_elements = elements[element_markers == int(marker)]
        if magnetic_elements.size == 0:
            signatures.append(
                {
                    "geometry_name": geometry_name,
                    "marker": int(marker),
                    "node_count": 0,
                    "tetra_count": 0,
                    "edge_count": 0,
                    "coordinate_quantization_m": 1.0e-12,
                    "digest": None,
                }
            )
            continue
        edges = magnetic_elements[:, edge_pairs].reshape(-1, 2)
        edges.sort(axis=1)
        unique_edges = np.unique(edges, axis=0)
        node_ids = np.unique(magnetic_elements.reshape(-1))
        rounded_nodes = np.round(nodes[node_ids] / 1.0e-12).astype(np.int64)
        coordinate_order = np.lexsort(rounded_nodes.T[::-1])
        canonical_node_ids = node_ids[coordinate_order]
        sorted_rounded_nodes = rounded_nodes[coordinate_order]
        node_remap = {
            int(node_id): index
            for index, node_id in enumerate(canonical_node_ids)
        }
        canonical_elements = np.asarray(
            [
                sorted(node_remap[int(node_id)] for node_id in element)
                for element in magnetic_elements
            ],
            dtype=np.int32,
        )
        canonical_elements = canonical_elements[
            np.lexsort(canonical_elements.T[::-1])
        ]
        digest = hashlib.sha256()
        digest.update(sorted_rounded_nodes.tobytes())
        digest.update(canonical_elements.tobytes())
        signature = digest.hexdigest()
        if mesh.quadratic_geometry is not None:
            selected = mesh.quadratic_geometry.subset(
                canonical_elements, parent_vertices=canonical_node_ids,
            )
            signature = selected.fingerprint(signature)
        signatures.append(
            {
                "geometry_name": geometry_name,
                "marker": int(marker),
                "node_count": int(node_ids.size),
                "tetra_count": int(magnetic_elements.shape[0]),
                "edge_count": int(unique_edges.shape[0]),
                "coordinate_quantization_m": 1.0e-12,
                "digest": signature,
            }
        )
    return signatures


def _periodic_pair_counts_by_id(pairs: list[dict[str, object]]) -> dict[str, int]:
    counts: dict[str, int] = {}
    for pair in pairs:
        pair_id = str(pair.get("pair_id", "")).strip()
        if not pair_id:
            pair_id = "<missing>"
        counts[pair_id] = counts.get(pair_id, 0) + 1
    return dict(sorted(counts.items()))


def _frozen_magnetic_submesh_invariants(
    mesh: MeshData,
    region_markers: list[dict[str, object]],
) -> dict[str, object]:
    return {
        "node_count": int(mesh.n_nodes),
        "element_count": int(mesh.n_elements),
        "interface_boundary_face_count": int(np.asarray(mesh.boundary_faces).shape[0]),
        "periodic_boundary_pair_count": len(mesh.periodic_boundary_pairs),
        "periodic_node_pair_count": len(mesh.periodic_node_pairs),
        "periodic_boundary_pair_counts_by_id": _periodic_pair_counts_by_id(
            mesh.periodic_boundary_pairs
        ),
        "periodic_node_pair_counts_by_id": _periodic_pair_counts_by_id(
            mesh.periodic_node_pairs
        ),
        "magnetic_submesh_signatures": _magnetic_submesh_signatures(
            mesh,
            region_markers,
        ),
    }


def _load_frozen_magnetic_submesh_invariants_report(
    report_path: Path,
) -> dict[str, object]:
    payload = json.loads(report_path.read_text(encoding="utf-8"))
    if not isinstance(payload, Mapping):
        raise ValueError(
            f"frozen magnetic submesh report {report_path} must contain a JSON object"
        )
    invariants = payload.get("frozen_magnetic_submesh_invariants")
    if not isinstance(invariants, Mapping):
        return {}
    return dict(invariants)


def _invariant_path(base: str, key: str) -> str:
    if base:
        return f"{base}[{key!r}]"
    return key


def _assert_frozen_magnetic_submesh_invariants(
    expected: Mapping[str, object],
    candidate: Mapping[str, object],
    *,
    context: str,
) -> None:
    ordered_keys = [
        "node_count",
        "element_count",
        "interface_boundary_face_count",
        "periodic_boundary_pair_count",
        "periodic_boundary_pair_counts_by_id",
        "periodic_node_pair_counts_by_id",
        "periodic_node_pair_count",
        "magnetic_submesh_signatures",
    ]

    def compare(expected_value: object, candidate_value: object, path: str) -> None:
        if isinstance(expected_value, Mapping) and isinstance(candidate_value, Mapping):
            for key in sorted(expected_value):
                next_path = _invariant_path(path, str(key))
                if key not in candidate_value:
                    raise ValueError(
                        "inconsistent frozen magnetic submesh "
                        f"({context}): {next_path} expected {expected_value[key]!r}, got <missing>"
                    )
                compare(expected_value[key], candidate_value[key], next_path)
            return
        if expected_value != candidate_value:
            raise ValueError(
                "inconsistent frozen magnetic submesh "
                f"({context}): {path} expected {expected_value!r}, got {candidate_value!r}"
            )

    for key in ordered_keys:
        if key not in expected:
            continue
        if key not in candidate:
            raise ValueError(
                "inconsistent frozen magnetic submesh "
                f"({context}): {key} expected {expected[key]!r}, got <missing>"
            )
        compare(expected[key], candidate[key], key)


def realize_fem_domain_mesh_asset(
    geometries: list[Geometry],
    hints: FEM,
    *,
    geometry_order: _GeometryOrderInput = _GeometryOrderDefault.FROM_HINTS,
    study_universe: Mapping[str, object] | None = None,
    mesh_workflow: Mapping[str, object] | None = None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None = None,
    assembly_policy: SharedMeshAssemblyPolicy | None = None,
    object_regions: list[dict[str, object]] | None = None,
) -> tuple[MeshData, list[dict[str, object]]]:
    """Build a shared mesh using the geometry order contract of :func:`realize_fem_mesh_asset`."""
    mesh, region_markers, _report = _realize_fem_domain_mesh_asset_from_components_impl(
        geometries,
        hints,
        study_universe=study_universe,
        geometry_order=geometry_order,
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
        assembly_policy=assembly_policy,
        object_regions=object_regions,
    )
    return mesh, region_markers


def _resolved_swept_transition_policy(
    mesh_workflow: Mapping[str, object] | None,
) -> str | None:
    if not isinstance(mesh_workflow, Mapping):
        return None
    raw_per_geometry = mesh_workflow.get("per_geometry")
    if isinstance(raw_per_geometry, list) and len(raw_per_geometry) == 1:
        recipe = raw_per_geometry[0]
        if isinstance(recipe, Mapping):
            value = recipe.get("transition_policy")
            if isinstance(value, str) and value.strip():
                return value.strip()
    for section in ("mesh_options", "default_mesh"):
        block = mesh_workflow.get(section)
        if isinstance(block, Mapping):
            value = block.get("transition_policy")
            if isinstance(value, str) and value.strip():
                return value.strip()
    return None


def _qualified_mixed_per_geometry_body_hmax(
    mesh_workflow: Mapping[str, object] | None,
    geometries: list[Geometry],
) -> float | None:
    if not isinstance(mesh_workflow, Mapping):
        return None
    raw_per_geometry = mesh_workflow.get("per_geometry")
    if raw_per_geometry in (None, []):
        return None
    if not isinstance(raw_per_geometry, list) or len(raw_per_geometry) != 1:
        raise ValueError(
            "qualified mixed shared-domain route rejects: per-geometry controls"
        )
    recipe = raw_per_geometry[0]
    if not isinstance(recipe, Mapping) or len(geometries) != 1:
        raise ValueError(
            "qualified mixed shared-domain route rejects: per-geometry controls"
        )

    allowed_keys = {
        "geometry",
        "geometry_name",
        "object_id",
        "object_name",
        "mode",
        "size_mode",
        "hmax",
        "maximum_element_size",
        "hmin",
        "minimum_element_size",
        "order",
        "interface_hmax",
        "interface_thickness",
        "transition_distance",
        "edge_hmax",
        "edge_maximum_element_size",
        "edge_thickness",
        "edge_transition_distance",
        "corner_hmax",
        "corner_maximum_element_size",
        "corner_extent",
        "corner_transition_distance",
        "mesh_strategy",
        "through_thickness_elements",
        "through_thickness_distribution",
        "through_thickness_element_ratio",
        "through_thickness_symmetric",
        "sweep_face_meshing",
        "topology",
        "sweep_direction",
        "element_family",
        "transition_policy",
        "exact_layer_count",
        "build_requested",
        # Standard UI-serialized / inherited tetrahedral controls that are
        # benign or adapted when an object requests swept_prism / swept_hex.
        "optimize",
        "size_preset",
        "calibrate_for",
        "curvature_factor",
        "growth_rate",
        "maximum_element_growth_rate",
        "narrow_regions",
        "narrow_region_resolution",
        "source",
    }
    # Study authoring retains explicit defaults. They leave the qualified
    # recipe intact only when neither global block supplies a different value.
    global_controls = [
        block for section in ("mesh_options", "default_mesh")
        if isinstance(block := mesh_workflow.get(section), Mapping)
    ]
    neutral_controls = {
        **_NEUTRAL_OBJECT_MESH_CONTROLS,
        "algorithm_2d": ALGO_2D_FRONTAL_DELAUNAY,
        "algorithm_3d": ALGO_3D_DELAUNAY,
        "compute_quality": True,
        "per_element_quality": True,
    }
    for key, default in neutral_controls.items():
        aliases = (key, "optimize_iters") if key == "optimize_iterations" else (key,)
        if all(
            _is_default_mesh_control(recipe[alias], default)
            for alias in aliases if recipe.get(alias) is not None
        ) and all(
            _is_default_mesh_control(block[alias], default)
            for block in global_controls for alias in aliases
            if block.get(alias) is not None
        ):
            allowed_keys.update(aliases)

    unsupported = sorted(str(key) for key in recipe if key not in allowed_keys)

    def read_size(key: str, alias: str) -> tuple[float | None, bool]:
        raw = [recipe[name] for name in (key, alias) if recipe.get(name) not in (None, "")]
        if not raw:
            return None, True
        values = [_coerce_positive_float(item) for item in raw]
        size = values[0]
        if size is None:
            return None, False
        return size, all(
            value is not None and math.isclose(value, size, rel_tol=1e-9, abs_tol=1e-18)
            for value in values[1:]
        )

    body_hmax, hmax_is_canonical = read_size("maximum_element_size", "hmax")
    _, hmin_is_canonical = read_size("minimum_element_size", "hmin")
    optional_size_keys = (
        "interface_hmax",
        "interface_thickness",
        "transition_distance",
        "edge_hmax",
        "edge_thickness",
        "edge_transition_distance",
        "corner_hmax",
        "corner_extent",
        "corner_transition_distance",
    )
    invalid_size_keys = [
        key
        for key in optional_size_keys
        if recipe.get(key) not in (None, "")
        and _coerce_positive_float(recipe.get(key)) is None
    ]
    geometry_names = _geometry_name_aliases(geometries[0].geometry_name)
    geometry_matched = any(
        isinstance(recipe.get(key), str)
        and str(recipe.get(key)).strip() in geometry_names
        for key in ("geometry", "geometry_name", "object_id", "object_name")
    )
    strategy = recipe.get("mesh_strategy")
    transition_policy = recipe.get("transition_policy")
    is_swept_hex = strategy == "swept_hex"
    is_pure_prism = transition_policy == "pure_prism"
    raw_layers = recipe.get("through_thickness_elements")
    layers_valid = (
        raw_layers is None
        or (
            not isinstance(raw_layers, bool)
            and isinstance(raw_layers, int)
            and (
                int(raw_layers) >= 1
                if (is_pure_prism or is_swept_hex)
                else int(raw_layers) in (1, 2, 3)
            )
        )
    )
    raw_dir = recipe.get("sweep_direction")
    sweep_direction_valid = raw_dir in (None, "auto", "x", "y", "z")
    raw_order = recipe.get("order")
    order_valid = raw_order in (None, 1)
    if is_swept_hex:
        strategy_checks = [
            ("through_thickness_distribution", recipe.get("through_thickness_distribution") in (None, "fixed", "linear", "exponential")),
            ("sweep_face_meshing", recipe.get("sweep_face_meshing") in (None, "quadrilateral")),
            ("topology", recipe.get("topology") in (None, "hexahedral")),
            ("element_family", recipe.get("element_family") in (None, "hex")),
            ("transition_policy", transition_policy in (None, "pure_hex", "pyramid_to_tetrahedra")),
            ("exact_layer_count", recipe.get("exact_layer_count") in (None, True)),
        ]
    else:
        strategy_checks = [
            ("mesh_strategy", strategy == "swept_prism"),
            ("through_thickness_distribution", recipe.get("through_thickness_distribution") in (None, "fixed", "uniform")),
            ("sweep_face_meshing", recipe.get("sweep_face_meshing") in (None, "triangular")),
            ("topology", recipe.get("topology") in (None, "prismatic")),
            ("element_family", recipe.get("element_family") in (None, "prism")),
            ("transition_policy", transition_policy in (None, "pyramid_to_tetrahedra", "pure_prism")),
            ("exact_layer_count", recipe.get("exact_layer_count") in (None, True)),
        ]
    failed_checks = [
        name
        for name, ok in (
            ("geometry", geometry_matched),
            ("mode", recipe.get("mode") in (None, "custom", "inherit")),
            ("hmax", hmax_is_canonical),
            ("hmin", hmin_is_canonical),
            ("order", order_valid),
            ("through_thickness_elements", layers_valid),
            ("sweep_direction", sweep_direction_valid),
            *strategy_checks,
        )
        if not ok
    ]
    if unsupported or invalid_size_keys or failed_checks:
        rejected = list(dict.fromkeys([*unsupported, *invalid_size_keys, *failed_checks]))
        detail = f" ({', '.join(rejected)})" if rejected else ""
        raise ValueError(
            "qualified mixed shared-domain route rejects: "
            f"per-geometry controls{detail}"
        )
    return body_hmax


def _resolve_mixed_v2_body_hmaxes(
    components: tuple[Box, Geometry, Cylinder, Cylinder, tuple[float, float, float]],
    hints: FEM,
    *,
    mesh_workflow: Mapping[str, object] | None,
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None,
) -> tuple[float, float]:
    """Resolve the independent Box and annulus targets without merging them."""
    box, ring_geometry, _outer, _inner, _offset = components
    owner_names = (box.geometry_name, ring_geometry.geometry_name)
    values: list[float] = []
    for geometry in (box, ring_geometry):
        target = resolve_object_preview_target(
            geometry,
            hints,
            mesh_workflow=mesh_workflow,
            per_object_recipes=dict(per_object_recipes or {}),
            owner_geometry_names=owner_names,
        )
        if target.order != 1:
            raise ValueError(
                "mixed_v2_mesh_policy_rejects: every magnetic body must use order=1"
            )
        if not math.isfinite(float(target.hmax)) or float(target.hmax) <= 0.0:
            raise ValueError(
                f"mixed_v2_mesh_policy_rejects: {geometry.geometry_name!r} hmax is invalid"
            )
        values.append(float(target.hmax))
    return values[0], values[1]


def _unwrap_translated_coaxial_primitive(
    geometry: Geometry,
) -> tuple[Box | Cylinder | Cone, tuple[float, float, float]] | None:
    cur: Geometry = geometry
    dx = dy = dz = 0.0
    while isinstance(cur, Translate):
        dx += float(cur.offset[0])
        dy += float(cur.offset[1])
        dz += float(cur.offset[2])
        cur = cur.geometry
    if isinstance(cur, (Box, Cylinder, Cone)):
        return cur, (dx, dy, dz)
    return None


def _box_spacer_stack_auto_sweep(
    geometries: Sequence[Geometry],
    *,
    body_material_fields: Mapping[str, Mapping[str, object]] | None,
    auxiliary_geometry_roles: Mapping[str, str] | None,
    spacer_kinds_by_pair: Mapping[tuple[str, str], str] | None,
    mesh_workflow: Mapping[str, object] | None,
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None,
) -> bool:
    """Recognize an authored physical spacer without overriding explicit mesh strategies."""
    if len(geometries) != 3 or not body_material_fields or len(body_material_fields) != 2:
        return False
    if not spacer_kinds_by_pair or not auxiliary_geometry_roles:
        return False
    geometry_names = {geom.geometry_name for geom in geometries}
    if not set(body_material_fields).issubset(geometry_names):
        return False
    spacer_names = geometry_names - set(body_material_fields)
    if len(spacer_names) != 1 or not any(
        name in spacer_names and str(role).strip().lower() in {"conductor", "electrode"}
        for name, role in auxiliary_geometry_roles.items()
    ):
        return False
    if not all(
        (unwrapped := _unwrap_translated_coaxial_primitive(geom)) is not None
        and isinstance(unwrapped[0], Box)
        for geom in geometries
    ):
        return False
    workflow = mesh_workflow or {}
    options = workflow.get("mesh_options")
    if isinstance(options, Mapping) and options.get("mesh_strategy") not in (None, "auto"):
        return False
    entries = workflow.get("per_geometry")
    if isinstance(entries, list) and any(
        isinstance(entry, Mapping) and entry.get("mesh_strategy") not in (None, "auto")
        for entry in entries
    ):
        return False
    return all(recipe.mesh_strategy in (None, "auto") for recipe in (per_object_recipes or {}).values())


def _resolve_coaxial_per_geometry_map(
    mesh_workflow: Mapping[str, object] | None,
    geometries: Sequence[Geometry],
    geometry_object_ids: Mapping[str, str] | None,
) -> dict[str, Mapping[str, object]]:
    """Map coaxial stack geometry names to per_geometry workflow overrides."""
    if not isinstance(mesh_workflow, Mapping):
        return {}
    raw_entries = mesh_workflow.get("per_geometry")
    if not isinstance(raw_entries, list):
        return {}
    rev_oid_to_geom: dict[str, str] = {}
    if geometry_object_ids:
        for gname, oid in geometry_object_ids.items():
            rev_oid_to_geom[str(oid)] = str(gname)
    geom_names = {g.geometry_name for g in geometries}
    alias_to_geom: dict[str, str] = {}
    for gname in geom_names:
        for alias in _geometry_name_aliases(gname):
            alias_to_geom.setdefault(alias, gname)
    per_geometry_by_name: dict[str, Mapping[str, object]] = {}
    for entry in raw_entries:
        if not isinstance(entry, Mapping):
            continue
        raw_owner = (
            entry.get("geometry")
            or entry.get("geometry_name")
            or entry.get("object_id")
        )
        if not isinstance(raw_owner, str) or not raw_owner.strip():
            continue
        key = raw_owner.strip()
        target_geom: str | None = None
        if key in geom_names:
            target_geom = key
        elif key in rev_oid_to_geom and rev_oid_to_geom[key] in geom_names:
            target_geom = rev_oid_to_geom[key]
        elif key in alias_to_geom:
            target_geom = alias_to_geom[key]
        if target_geom is not None:
            per_geometry_by_name.setdefault(target_geom, entry)
    return per_geometry_by_name


def _coaxial_stack_requests_swept_prism(
    geometries: Sequence[Geometry],
    *,
    surface_mesh_options: MeshOptions,
    mesh_workflow: Mapping[str, object] | None = None,
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None = None,
    body_material_fields: Mapping[str, Mapping[str, object]] | None = None,
    geometry_object_ids: Mapping[str, str] | None = None,
) -> bool:
    if surface_mesh_options.mesh_strategy == "swept_prism":
        return True
    per_geo_map = _resolve_coaxial_per_geometry_map(
        mesh_workflow,
        geometries,
        geometry_object_ids,
    )
    mag_geoms = [
        g
        for g in geometries
        if not body_material_fields or g.geometry_name in body_material_fields
    ]
    if not mag_geoms:
        return False
    for geom in mag_geoms:
        recipe = (per_object_recipes or {}).get(geom.geometry_name)
        pg = per_geo_map.get(geom.geometry_name)
        strategy = (
            recipe.mesh_strategy
            if recipe is not None and recipe.mesh_strategy is not None
            else (
                pg.get("mesh_strategy")
                if pg is not None and pg.get("mesh_strategy") is not None
                else surface_mesh_options.mesh_strategy
            )
        )
        if strategy != "swept_prism":
            return False
    return True


def _resolve_coaxial_swept_frustum_stack(
    geometries: Sequence[Geometry],
    *,
    surface_mesh_options: MeshOptions,
    mesh_workflow: Mapping[str, object] | None = None,
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None = None,
    body_material_fields: Mapping[str, Mapping[str, object]] | None = None,
    geometry_object_ids: Mapping[str, str] | None = None,
    auxiliary_geometry_roles: Mapping[str, str] | None = None,
    spacer_kinds_by_pair: Mapping[tuple[str, str], str] | None = None,
    vcma_interface_hints: Sequence[Mapping[str, object]] | None = None,
) -> tuple[list[CoaxialStackLayerSpec], tuple[float, float], list[tuple[str, int]]] | None:
    if not geometries:
        return None
    records: list[tuple[Geometry, float, float, float, float, float, float]] = []
    common_xy: tuple[float, float] | None = None
    box_size_xy: tuple[float, float] | None = None
    is_box_stack: bool | None = None
    for geom in geometries:
        unwrapped = _unwrap_translated_coaxial_primitive(geom)
        if unwrapped is None:
            return None
        prim, (dx, dy, dz) = unwrapped
        if is_box_stack is None:
            is_box_stack = isinstance(prim, Box)
        elif is_box_stack != isinstance(prim, Box):
            return None
        if isinstance(prim, Box):
            # Preserve the dedicated single-film path and its local size fields.
            if len(geometries) == 1:
                return None
            sx, sy, h = (float(v) for v in prim.size)
            if box_size_xy is None:
                box_size_xy = (sx, sy)
            elif not all(math.isclose(a, b, rel_tol=1.0e-12, abs_tol=0.0)
                         for a, b in zip(box_size_xy, (sx, sy), strict=True)):
                return None
            rb = rt = 0.0
        else:
            axis = tuple(float(v) for v in prim.axis)
            if abs(axis[0]) > 1.0e-12 or abs(axis[1]) > 1.0e-12 or abs(axis[2] - 1.0) > 1.0e-12:
                return None
            if isinstance(prim, Cylinder):
                rb = rt = float(prim.radius)
                h = float(prim.height)
            else:
                rb = float(prim.radius_bottom)
                rt = float(prim.radius_top)
                h = float(prim.height)
                if rb <= 0.0 or rt <= 0.0:
                    return None
        if common_xy is None:
            common_xy = (dx, dy)
        else:
            xy_tol = 1.0e-12 * min(box_size_xy) if box_size_xy is not None else 1.0e-12
            if abs(dx - common_xy[0]) > xy_tol or abs(dy - common_xy[1]) > xy_tol:
                return None
        records.append((geom, dz - 0.5 * h, dz + 0.5 * h, rb, rt, dx, dy))

    assert common_xy is not None
    records.sort(key=lambda item: (item[1], item[2]))
    is_spacer_flags = [
        bool(body_material_fields) and (geom.geometry_name not in body_material_fields)
        for geom, *_ in records
    ]
    if is_spacer_flags[0] or is_spacer_flags[-1]:
        return None
    for idx in range(1, len(records)):
        if is_spacer_flags[idx] and is_spacer_flags[idx - 1]:
            return None

    per_geometry_by_name = _resolve_coaxial_per_geometry_map(
        mesh_workflow,
        geometries,
        geometry_object_ids,
    )

    def _obj_id(geom: Geometry) -> str:
        return str((geometry_object_ids or {}).get(geom.geometry_name, geom.geometry_name))

    def _resolve_spacer_kind(
        lower_oid: str,
        upper_oid: str,
        spacer_geom_name: str | None = None,
    ) -> str:
        canon_pair = (lower_oid, upper_oid) if lower_oid <= upper_oid else (upper_oid, lower_oid)
        if spacer_kinds_by_pair:
            for cand in (canon_pair, (lower_oid, upper_oid), (upper_oid, lower_oid)):
                if cand in spacer_kinds_by_pair:
                    return str(spacer_kinds_by_pair[cand])
        if vcma_interface_hints:
            for hint in vcma_interface_hints:
                oid = str(hint.get("object_id", ""))
                nz = float(hint.get("normal_z", 0.0))
                if (oid == lower_oid and nz > 0.5) or (oid == upper_oid and nz < -0.5):
                    return "tunnel_barrier"
        if spacer_geom_name is not None and auxiliary_geometry_roles:
            role = str(auxiliary_geometry_roles.get(spacer_geom_name, "")).strip().lower()
            if role in {"conductor", "electrode"}:
                return "metallic_ohmic"
        return "insulating"

    specs: list[CoaxialStackLayerSpec] = []
    marker_pairs: list[tuple[str, int]] = []
    default_n_layers = int(surface_mesh_options.through_thickness_elements or 1)
    default_dist = str(surface_mesh_options.through_thickness_distribution or "fixed")
    default_ratio = float(
        surface_mesh_options.through_thickness_element_ratio
        if surface_mesh_options.through_thickness_element_ratio is not None
        else 1.0
    )
    default_sym = bool(surface_mesh_options.through_thickness_symmetric)
    next_body_marker = 1

    for idx, (geom, z_bot, z_top, rb, rt, _dx, _dy) in enumerate(records):
        recipe = (per_object_recipes or {}).get(geom.geometry_name)
        pg = per_geometry_by_name.get(geom.geometry_name)
        is_explicit_spacer = is_spacer_flags[idx]

        pg_layers = pg.get("through_thickness_elements") if pg is not None else None
        if recipe is not None and recipe.through_thickness_elements is not None:
            n_layers = int(recipe.through_thickness_elements)
        elif pg_layers is not None:
            n_layers = int(pg_layers)
        else:
            n_layers = 1 if is_explicit_spacer else default_n_layers
        if n_layers < 1:
            return None

        pg_dist = pg.get("through_thickness_distribution") if pg is not None else None
        dist = str(
            recipe.through_thickness_distribution
            if recipe is not None and recipe.through_thickness_distribution is not None
            else (pg_dist if pg_dist is not None else default_dist)
        )
        pg_ratio = pg.get("through_thickness_element_ratio") if pg is not None else None
        ratio = float(
            recipe.through_thickness_element_ratio
            if recipe is not None and recipe.through_thickness_element_ratio is not None
            else (pg_ratio if pg_ratio is not None else default_ratio)
        )
        sym = (
            True
            if (recipe is not None and recipe.through_thickness_symmetric)
            else (
                bool(pg["through_thickness_symmetric"])
                if pg is not None and pg.get("through_thickness_symmetric") is not None
                else default_sym
            )
        )

        obj_id = _obj_id(geom)
        if idx > 0:
            prev_geom, _pzb, p_z_top, _prb, p_rt, _pdx, _pdy = records[idx - 1]
            prev_obj_id = _obj_id(prev_geom)
            gap = z_bot - p_z_top
            if box_size_xy is not None:
                # A rectangular stack must share complete faces. Do not invent
                # a spacer for a gap or merge overlapping physical volumes.
                z_tol = 1.0e-12 * min(z_top - z_bot, p_z_top - records[idx - 1][1])
                if abs(gap) > z_tol:
                    return None
            if is_explicit_spacer or is_spacer_flags[idx - 1]:
                if abs(gap) > 1.0e-12:
                    return None
                if not math.isclose(p_rt, rb, rel_tol=1.0e-12, abs_tol=1.0e-15):
                    return None

        if is_explicit_spacer:
            lower_oid = _obj_id(records[idx - 1][0])
            upper_oid = _obj_id(records[idx + 1][0])
            specs.append(
                CoaxialStackLayerSpec(
                    object_id=obj_id,
                    z_bottom_m=z_bot,
                    z_top_m=z_top,
                    radius_bottom_m=rb,
                    radius_top_m=rt,
                    box_size_xy_m=box_size_xy,
                    n_layers=n_layers,
                    body_marker=0,
                    material_marker=0,
                    is_spacer=True,
                    spacer_kind=_resolve_spacer_kind(
                        lower_oid,
                        upper_oid,
                        geom.geometry_name,
                    ),
                    top_interface_name=f"Gamma_{lower_oid}_{upper_oid}",
                    distribution=dist,
                    element_ratio=ratio,
                    symmetric=sym,
                )
            )
            continue

        mat_vals = (
            dict(body_material_fields[geom.geometry_name])
            if body_material_fields is not None and geom.geometry_name in body_material_fields
            else None
        )
        bm = next_body_marker
        next_body_marker += 1
        marker_pairs.append((geom.geometry_name, bm))
        contact_with_below: str | None = None
        mat_basis: str | None = None
        if idx > 0:
            if is_spacer_flags[idx - 1]:
                contact_with_below = "spacer_coupled"
            else:
                prev_geom, _pzb, p_z_top, _prb, p_rt, _pdx, _pdy = records[idx - 1]
                prev_obj_id = _obj_id(prev_geom)
                gap = z_bot - p_z_top
                if gap < -1.0e-12:
                    return None
                if gap > 1.0e-13:
                    iface_name = f"Gamma_{prev_obj_id}_{obj_id}"
                    specs.append(
                        CoaxialStackLayerSpec(
                            object_id=f"spacer_{bm - 1}_{prev_obj_id}_{obj_id}",
                            z_bottom_m=p_z_top,
                            z_top_m=z_bot,
                            radius_bottom_m=p_rt,
                            radius_top_m=rb,
                            box_size_xy_m=box_size_xy,
                            n_layers=1,
                            body_marker=0,
                            material_marker=0,
                            is_spacer=True,
                            spacer_kind=_resolve_spacer_kind(
                                prev_obj_id,
                                obj_id,
                                None,
                            ),
                            top_interface_name=iface_name,
                        )
                    )
                    contact_with_below = "spacer_coupled"
                else:
                    if not math.isclose(p_rt, rb, rel_tol=1.0e-12, abs_tol=1.0e-15):
                        return None
                    contact_with_below = "touching_conformal"
                    mat_basis = "element_dg0"
                    # CoaxialStackLayerSpec on both sides of touching_conformal will get element_dg0 in generator.
        specs.append(
            CoaxialStackLayerSpec(
                object_id=obj_id,
                z_bottom_m=z_bot,
                z_top_m=z_top,
                radius_bottom_m=rb,
                radius_top_m=rt,
                box_size_xy_m=box_size_xy,
                n_layers=n_layers,
                body_marker=bm,
                material_marker=bm,
                is_spacer=False,
                material_values=mat_vals,
                material_basis=mat_basis,
                contact_with_below=contact_with_below,
                distribution=dist,
                element_ratio=ratio,
                symmetric=sym,
            )
        )
    return specs, common_xy, marker_pairs


def _realize_fem_domain_mesh_asset_from_components_impl(
    geometries: list[Geometry],
    hints: FEM,
    *,
    geometry_order: _GeometryOrderInput = _GeometryOrderDefault.FROM_HINTS,
    study_universe: Mapping[str, object] | None = None,
    mesh_workflow: Mapping[str, object] | None = None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None = None,
    assembly_policy: SharedMeshAssemblyPolicy | None = None,
    object_regions: list[dict[str, object]] | None = None,
    body_material_fields: Mapping[str, Mapping[str, object]] | None = None,
    geometry_object_ids: Mapping[str, str] | None = None,
    auxiliary_geometry_roles: Mapping[str, str] | None = None,
    spacer_kinds_by_pair: Mapping[tuple[str, str], str] | None = None,
    vcma_interface_hints: Sequence[Mapping[str, object]] | None = None,
) -> tuple[MeshData, list[dict[str, object]], SharedDomainBuildReport]:
    """Component-aware shared FEM domain mesh with stable geometry identity.

    Instead of concatenating all component STLs into a single anonymous file,
    each component is exported and imported individually so Gmsh maintains a
    per-component volume/surface mapping throughout the meshing pipeline.

    The legacy linear route may retry using STL. An explicit CAD geometry
    request must never replace a failed OCC projection with a faceted mesh.
    """
    geometry_order, geometry_options = _asset_geometry_request(hints, geometry_order)
    if not geometries:
        raise ValueError("shared FEM domain mesh requires at least one geometry")
    # Do this before study-universe resolution or any cache/Gmsh work.  A
    # non-default policy is not silently downgraded to the canonical builder.
    assembly_policy = _validate_shared_mesh_assembly_policy(assembly_policy)
    from ._curved_workflow import build_shell, has_curved_operations, shell_recipe

    shell = None
    if mesh_workflow and has_curved_operations(mesh_workflow):
        if (per_object_recipes or object_regions or auxiliary_geometry_roles or hints.mesh
                or spacer_kinds_by_pair or vcma_interface_hints):
            raise ValueError("woodpile_shell requires one generated body without other mesh recipes or regions")
        shell = shell_recipe(
            mesh_workflow, geometries, geometry_order=geometry_order,
            geometry_object_ids=geometry_object_ids, universe=study_universe,
        )
    else:
        _validate_declared_mesh_operations(mesh_workflow)
    _validate_per_object_recipe_operations(per_object_recipes)
    frozen_payload = _validate_domain_mesh_workflow(mesh_workflow)
    from ._gmsh_occ import _requires_rod_provenance
    from ._cad_entities import requires_cad
    from fullmag.model.geometry import contains_woodpile

    needs_cad = requires_cad(mesh_workflow)
    if needs_cad and frozen_payload is not None:
        raise ValueError("CAD selection is unavailable on a frozen magnetic submesh")

    needs_woodpile_occ = any(contains_woodpile(g) for g in geometries)
    rod_provenance = {g.geometry_name for g in geometries if _requires_rod_provenance(g)}
    if rod_provenance and len({g.geometry_name for g in geometries}) != len(geometries):
        raise ValueError("woodpile rod ownership requires distinct geometry names")
    if rod_provenance and frozen_payload is not None:
        raise ValueError("woodpile rod ownership is unavailable in a frozen magnetic submesh")

    airbox = _study_universe_airbox_options(geometries, study_universe)
    implicit_iec_body_only = bool(study_universe and study_universe.get("_implicit_iec_body_only"))
    if implicit_iec_body_only and not _box_spacer_stack_auto_sweep(
        geometries, body_material_fields=body_material_fields,
        auxiliary_geometry_roles=auxiliary_geometry_roles, spacer_kinds_by_pair=spacer_kinds_by_pair,
        mesh_workflow=mesh_workflow, per_object_recipes=per_object_recipes,
    ):
        raise ValueError("implicit IEC body-only domain requires an authored box spacer stack")
    if airbox is None and not implicit_iec_body_only:
        raise ValueError(
            "shared FEM domain mesh generation requires a declared study universe "
            "(manual size/center or auto padding)"
        )

    applied_operations: list[MeshOperationStatus] = []
    if shell is not None:
        if rod_provenance or needs_cad or airbox is None:
            raise ValueError("woodpile_shell requires union rods, a box and no extra CAD selections")
        try:
            merged_mesh, applied_operations = build_shell(geometries[0], shell, airbox)
            merged_mesh.validate_strict(require_positive_orientation=True)
        except Exception as exc:
            emit_progress_event({
                "kind": "mesh_build_failed", "phase": "woodpile_shell",
                "shared_domain_build_mode": "conformal_occ",
                "error": _mesh_build_failure_text(exc),
                "message": "Curved shell and air mesh build failed",
            })
            raise
        region_markers = [{"geometry_name": geometries[0].geometry_name, "marker": 1}]
        mesh_options = MeshOptions(hmin=shell.hmin)
        build_mode = "conformal_occ"
        signatures = _magnetic_submesh_signatures(merged_mesh, region_markers)
        summary_message = "Curved shell and air mesh build finished"
    elif frozen_payload is not None:
        _check_linear_geometry(frozen_payload.mesh, geometry_order)
        air_mesh_source = _frozen_magnetic_submesh_air_mesh_source(mesh_workflow)
        if geometry_options and air_mesh_source is None:
            raise ValueError(
                f"geometry_order={geometry_order!r} requires an explicit frozen air mesh; "
                "regenerating air from STL would lose CAD geometry"
            )
        if air_mesh_source is None:
            air_mesh = _generate_air_mesh_for_frozen_magnetic_submesh(
                frozen=frozen_payload,
                geometries=geometries,
                hints=hints,
                airbox=airbox,
                mesh_workflow=mesh_workflow,
                per_object_recipes=per_object_recipes,
                object_regions=object_regions,
            )
        else:
            air_mesh = MeshData.load(Path(air_mesh_source).expanduser())
        _check_linear_geometry(air_mesh, geometry_order)
        if geometry_order == "quadratic" and (
            frozen_payload.mesh.quadratic_geometry is None or air_mesh.quadratic_geometry is None
        ):
            raise ValueError("geometry_order='quadratic' requires geometry on both frozen meshes")
        merged_mesh = _merge_frozen_magnetic_submesh_with_air_mesh(
            frozen_payload,
            air_mesh,
        )
        merged_mesh.validate_strict()
        mesh_options = _mesh_options_from_runtime_metadata(
            mesh_workflow,
            geometries=geometries,
            default_hmax=_shared_domain_size_field_default_hmax(hints, airbox),
            bounds_by_name={},
            component_aware=False,
            per_object_recipes=per_object_recipes,
            object_regions=object_regions,
        )
        region_markers = [dict(marker) for marker in frozen_payload.region_markers]
        build_mode = "frozen_magnetic_submesh_merge"
        signatures = frozen_payload.magnetic_submesh_signatures
        summary_message = "Frozen magnetic submesh and air mesh merge finished"

    if shell is not None or frozen_payload is not None:
        requested_airbox_hmax, requested_hmax_by_geometry = _resolve_requested_partition_hmaxs(
            geometries, hints, airbox=airbox, mesh_workflow=mesh_workflow,
            per_object_recipes=per_object_recipes,
        )
        _emit_shared_domain_mesh_summary(
            merged_mesh,
            region_markers,
            requested_airbox_hmax=requested_airbox_hmax,
            requested_hmax_by_geometry=requested_hmax_by_geometry,
        )
        report = _build_shared_domain_build_report(
            geometries,
            hints,
            airbox=airbox,
            mesh_workflow=mesh_workflow,
            per_object_recipes=per_object_recipes,
            size_fields=list(mesh_options.size_fields),
            lower_bound_fields=list(mesh_options.lower_bound_fields),
            region_markers=region_markers,
            build_mode=build_mode,
            fallbacks_triggered=[],
            mesh_options=mesh_options,
            realized_mesh=merged_mesh,
            geometry_object_ids=geometry_object_ids,
            object_regions=object_regions,
            magnetic_submesh_signatures=signatures,
        )
        if applied_operations:
            report = _dc_replace(
                report, operation_statuses=[*report.operation_statuses, *applied_operations],
            )
        emit_progress_event(
            {
                "kind": "mesh_build_summary",
                "shared_domain_build_mode": report.build_mode,
                "n_nodes": merged_mesh.n_nodes,
                "n_elements": merged_mesh.n_elements,
                "n_boundary_faces": merged_mesh.n_boundary_faces,
                "mesh_statistics": merged_mesh.statistics_ir("shared_domain"),
                **{k: v for k, v in report.to_dict().items() if k != "build_mode"},
                "message": summary_message,
            }
        )
        return merged_mesh, region_markers, report

    from ._gmsh_occ import _region_uses_conformal_occ_realization

    conformal_object_regions = [
        region
        for region in (object_regions or [])
        if region.get("enabled", True)
        and _region_uses_conformal_occ_realization(region)
    ]
    surface_mesh_options = _mesh_options_from_runtime_metadata(
        mesh_workflow,
        geometries=geometries,
        default_hmax=float(hints.hmax),
        bounds_by_name=None,
        include_size_fields=False,
    )
    # Reject the unsupported mixed-periodic combination at the planner
    # boundary, before OCC/STL preparation or any Gmsh invocation.  This keeps
    # the DSL/UI contract aligned with the typed and native validators.
    from ._gmsh_types import validate_periodic_mesh_options

    validate_periodic_mesh_options(
        surface_mesh_options,
        context="shared-domain mesh planner",
    )
    mixed_v2_components = _disconnected_mixed_p1_pair(geometries)
    mixed_v2_candidate = mixed_v2_components is not None
    mixed_v2_box_requests_sweep = (
        surface_mesh_options.mesh_strategy == "swept_prism"
    )
    if mixed_v2_components is not None and not mixed_v2_box_requests_sweep:
        mixed_box, mixed_ring, _mixed_outer, _mixed_inner, _mixed_offset = (
            mixed_v2_components
        )
        resolved_mixed_overrides = _resolve_per_geometry_overrides(
            mesh_workflow.get("per_geometry")
            if isinstance(mesh_workflow, Mapping)
            else None,
            geometries=[mixed_box, mixed_ring],
            owner_geometry_names=(
                mixed_box.geometry_name,
                mixed_ring.geometry_name,
            ),
            missing_error_code="mesh_geometry_owner_binding_missing",
        )
        box_override = resolved_mixed_overrides.get(mixed_box.geometry_name)
        mixed_v2_box_requests_sweep = bool(
            isinstance(box_override, Mapping)
            and box_override.get("mesh_strategy") == "swept_prism"
        )
    mixed_v2_direct = (
        mixed_v2_components is not None
        and airbox is not None
        and mixed_v2_box_requests_sweep
        and frozen_payload is None
        and not conformal_object_regions
        and hints.order == 1
    )
    mixed_v2_hmaxes: tuple[float, float] | None = None
    mixed_v2_layers: int | None = None
    if mixed_v2_direct:
        assert mixed_v2_components is not None
        mixed_v2_hmaxes = _resolve_mixed_v2_body_hmaxes(
            mixed_v2_components,
            hints,
            mesh_workflow=mesh_workflow,
            per_object_recipes=per_object_recipes,
        )
        mixed_v2_layers = int(surface_mesh_options.through_thickness_elements or 1)
        if mixed_v2_layers not in (1, 2, 3):
            raise ValueError(
                "mixed_v2_mesh_policy_rejects: exact layer count must be 1, 2 or 3"
            )
        if surface_mesh_options.algorithm_2d != 6:
            raise ValueError(
                "mixed_v2_mesh_policy_rejects: algorithm_2d must be 6"
            )
        if surface_mesh_options.algorithm_3d not in (1, 10):
            raise ValueError(
                "mixed_v2_mesh_policy_rejects: algorithm_3d must be 1 or 10"
            )
        if surface_mesh_options.optimize not in (None, "Gmsh"):
            raise ValueError(
                "mixed_v2_mesh_policy_rejects: optimizer must be None or 'Gmsh'"
            )
        if surface_mesh_options.periodic_pair_ids:
            raise ValueError(
                "mixed_v2_mesh_policy_rejects: periodic pairs are unsupported"
            )
        for recipe_name, recipe in (per_object_recipes or {}).items():
            if recipe.size_fields or recipe.operations:
                raise ValueError(
                    "mixed_v2_mesh_policy_rejects: explicit size fields/operations "
                    f"for {recipe_name!r} are not part of the certified route"
                )
            for field_name in ("algorithm_2d", "algorithm_3d"):
                value = getattr(recipe, field_name)
                expected_value = (
                    6
                    if field_name == "algorithm_2d"
                    else int(surface_mesh_options.algorithm_3d)
                )
                if value is not None and int(value) != expected_value:
                    raise ValueError(
                        "mixed_v2_mesh_policy_rejects: per-object algorithm differs "
                        f"for {recipe_name!r}"
                    )
            if recipe.optimize not in (None, surface_mesh_options.optimize):
                raise ValueError(
                    "mixed_v2_mesh_policy_rejects: per-object optimizer differs "
                    f"for {recipe_name!r}"
                )
            if recipe.boundary_layer_count is not None:
                raise ValueError(
                    "mixed_v2_mesh_policy_rejects: per-object boundary layer"
                )
        raw_mesh_options = (
            mesh_workflow.get("mesh_options", {})
            if isinstance(mesh_workflow, Mapping)
            else {}
        )
        if isinstance(raw_mesh_options, Mapping) and raw_mesh_options.get("size_fields"):
            raise ValueError(
                "mixed_v2_mesh_policy_rejects: explicit size fields are unsupported"
            )
        resolved_mixed_overrides = _resolve_per_geometry_overrides(
            mesh_workflow.get("per_geometry")
            if isinstance(mesh_workflow, Mapping)
            else None,
            geometries=[mixed_v2_components[0], mixed_v2_components[1]],
            owner_geometry_names=(
                mixed_v2_components[0].geometry_name,
                mixed_v2_components[1].geometry_name,
            ),
            missing_error_code="mesh_geometry_owner_binding_missing",
        )
    qualified_mixed_body_hmax: float | None = None
    if mixed_v2_candidate and not mixed_v2_direct:
        raise ValueError(
            "mixed_v2_mesh_policy_requires: the Box body must request the "
            "qualified swept_prism shared-domain route"
        )
    resolved_transition_policy = _resolved_swept_transition_policy(mesh_workflow)
    is_pure_prism_policy = resolved_transition_policy == "pure_prism"
    coaxial_swept_requested = _coaxial_stack_requests_swept_prism(
        geometries,
        surface_mesh_options=surface_mesh_options,
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
        body_material_fields=body_material_fields,
        geometry_object_ids=geometry_object_ids,
    )
    auto_box_spacer_stack = _box_spacer_stack_auto_sweep(
        geometries,
        body_material_fields=body_material_fields,
        auxiliary_geometry_roles=auxiliary_geometry_roles,
        spacer_kinds_by_pair=spacer_kinds_by_pair,
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
    )
    coaxial_swept_requested = coaxial_swept_requested or auto_box_spacer_stack
    coaxial_stack = (
        _resolve_coaxial_swept_frustum_stack(
            geometries,
            surface_mesh_options=surface_mesh_options,
            mesh_workflow=mesh_workflow,
            per_object_recipes=per_object_recipes,
            body_material_fields=body_material_fields,
            geometry_object_ids=geometry_object_ids,
            auxiliary_geometry_roles=auxiliary_geometry_roles,
            spacer_kinds_by_pair=spacer_kinds_by_pair,
            vcma_interface_hints=vcma_interface_hints,
        )
        if (
            coaxial_swept_requested
            and not mixed_v2_candidate
            and frozen_payload is None
            and not conformal_object_regions
            and hints.order == 1
        )
        else None
    )
    coaxial_swept_v3_direct = coaxial_stack is not None
    if auto_box_spacer_stack and not coaxial_swept_v3_direct:
        raise ValueError(
            "certified box spacer stack requires aligned XY footprints and contiguous Z layers "
            "with first-order conforming geometry"
        )

    from ._gmsh_occ import _unwrap_translated_geometry, is_occ_compatible

    per_geometry_strategies = _resolve_per_geometry_mesh_strategies(
        geometries,
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
        geometry_object_ids=geometry_object_ids,
        default_options=surface_mesh_options,
        default_order=int(hints.order),
    )
    any_explicit_per_geo_swept = any(
        bool(spec.get("explicit_per_geometry"))
        and spec.get("mesh_strategy") in {"swept_hex", "swept_prism"}
        for spec in per_geometry_strategies.values()
    )
    any_swept_hex_strategy = any(
        spec.get("mesh_strategy") == "swept_hex"
        for spec in per_geometry_strategies.values()
    )
    single_unwrapped_box: Box | None = None
    single_unwrapped_box_center: tuple[float, float, float] | None = None
    if len(geometries) == 1:
        _single_base, _single_offset = _unwrap_translated_geometry(geometries[0])
        if isinstance(_single_base, Box):
            single_unwrapped_box = _single_base
            single_unwrapped_box_center = _single_offset

    multi_object_mixed_occ_direct = (
        airbox is not None
        and frozen_payload is None
        and not mixed_v2_candidate
        and not coaxial_swept_v3_direct
        and is_occ_compatible(geometries)
        and (
            (len(geometries) > 1 and (any_explicit_per_geo_swept or any_swept_hex_strategy))
            or (
                len(geometries) == 1
                and any_explicit_per_geo_swept
                and not isinstance(geometries[0], Box)
                and per_geometry_strategies[geometries[0].geometry_name]["mesh_strategy"]
                == "swept_prism"
                and isinstance(_unwrap_translated_geometry(geometries[0])[0], (Box, Cylinder))
            )
        )
    )

    swept_inherited_defaults_adapted = False
    if multi_object_mixed_occ_direct:
        for geom in geometries:
            spec = per_geometry_strategies[geom.geometry_name]
            strat = spec["mesh_strategy"]
            if strat not in {"swept_hex", "swept_prism"}:
                continue
            if int(hints.order) != 1 or int(spec["order"]) != 1:
                raise ValueError(
                    f"{strat} on '{geom.geometry_name}' currently supports first-order (P1) "
                    "elements; switch FEM polynomial order to 1."
                )
            base_geom, _offset = _unwrap_translated_geometry(geom)
            if strat == "swept_hex" and not isinstance(base_geom, Box):
                raise ValueError(
                    f"swept_hex on '{geom.geometry_name}' requires an axis-aligned Box geometry; "
                    "use free_tetrahedral for curved CSG or non-box geometries."
                )
            if strat == "swept_prism" and not isinstance(base_geom, (Box, Cylinder)):
                raise ValueError(
                    f"swept_prism on '{geom.geometry_name}' requires an axis-aligned Box or "
                    "Cylinder geometry; use free_tetrahedral for curved CSG or imported geometries."
                )
        if surface_mesh_options.optimize is not None:
            surface_mesh_options = _dc_replace(surface_mesh_options, optimize=None)
            swept_inherited_defaults_adapted = True
        if surface_mesh_options.algorithm_3d != 1:
            surface_mesh_options = _dc_replace(surface_mesh_options, algorithm_3d=1)
            swept_inherited_defaults_adapted = True

    if (
        not multi_object_mixed_occ_direct
        and surface_mesh_options.mesh_strategy in {"swept_prism", "swept_hex"}
        and not mixed_v2_candidate
        and not coaxial_swept_v3_direct
    ):
        # When an object explicitly authors swept_prism/swept_hex in per_geometry
        # (Control Room object-level workflow), strip inherited or UI-carried
        # tetrahedral-only defaults (optimize, hmin, non-qualified 2D/3D tet algos)
        # instead of rejecting the build. Keep strict rejection when a caller puts
        # both mesh_strategy="swept_prism" and optimize="Netgen" directly on global
        # mesh_options without per_geometry.
        per_geo_entries = (
            mesh_workflow.get("per_geometry")
            if isinstance(mesh_workflow, Mapping) and isinstance(mesh_workflow.get("per_geometry"), list)
            else []
        )
        per_geo_requested_swept = any(
            isinstance(e, Mapping)
            and e.get("mode") != "inherit"
            and e.get("mesh_strategy") in {"swept_prism", "swept_hex"}
            for e in per_geo_entries
        )
        if per_geo_requested_swept or surface_mesh_options.mesh_strategy == "swept_hex":
            if surface_mesh_options.optimize is not None:
                surface_mesh_options = _dc_replace(surface_mesh_options, optimize=None)
                swept_inherited_defaults_adapted = True
            if surface_mesh_options.hmin is not None:
                surface_mesh_options = _dc_replace(surface_mesh_options, hmin=None)
                swept_inherited_defaults_adapted = True
            if (
                surface_mesh_options.mesh_strategy == "swept_prism"
                and surface_mesh_options.through_thickness_distribution == "uniform"
            ):
                surface_mesh_options = _dc_replace(
                    surface_mesh_options, through_thickness_distribution="fixed"
                )
                swept_inherited_defaults_adapted = True
            if (
                surface_mesh_options.mesh_strategy == "swept_prism"
                and not is_pure_prism_policy
            ):
                per_geo_algo_2d = any(
                    isinstance(e, Mapping) and e.get("algorithm_2d") is not None
                    for e in per_geo_entries
                )
                per_geo_algo_3d = any(
                    isinstance(e, Mapping) and e.get("algorithm_3d") is not None
                    for e in per_geo_entries
                )
                if not per_geo_algo_2d and surface_mesh_options.algorithm_2d != 6:
                    surface_mesh_options = _dc_replace(surface_mesh_options, algorithm_2d=6)
                    swept_inherited_defaults_adapted = True
                if not per_geo_algo_3d and surface_mesh_options.algorithm_3d != 1:
                    surface_mesh_options = _dc_replace(surface_mesh_options, algorithm_3d=1)
                    swept_inherited_defaults_adapted = True

    if not multi_object_mixed_occ_direct and surface_mesh_options.mesh_strategy == "swept_hex":
        if len(geometries) != 1 or single_unwrapped_box is None:
            raise ValueError(
                "swept_hex requires an axis-aligned Box geometry; "
                "use free_tetrahedral for curved CSG or imported STL geometries."
            )
        if hints.order != 1:
            raise ValueError(
                "swept_hex currently supports first-order (P1 / hex8) elements; "
                "switch FEM polynomial order to 1."
            )
        qualified_mixed_body_hmax = _qualified_mixed_per_geometry_body_hmax(
            mesh_workflow,
            geometries,
        )

    if (
        not multi_object_mixed_occ_direct
        and surface_mesh_options.mesh_strategy == "swept_prism"
        and not mixed_v2_candidate
        and not coaxial_swept_v3_direct
    ):
        qualified_mixed_body_hmax = _qualified_mixed_per_geometry_body_hmax(
            mesh_workflow,
            geometries,
        )
        reasons: list[str] = []
        raw_mesh_options = (
            mesh_workflow.get("mesh_options", {})
            if isinstance(mesh_workflow, Mapping)
            else {}
        )
        if len(geometries) != 1 or not isinstance(geometries[0], Box):
            reasons.append("exactly one Box geometry")
        if frozen_payload is not None:
            reasons.append("frozen magnetic submesh")
        if per_object_recipes:
            reasons.append("per-object mesh recipes")
        if object_regions:
            reasons.append("object/conformal regions")
        if hints.order != 1:
            reasons.append("element order")
        if isinstance(raw_mesh_options, Mapping):
            if raw_mesh_options.get("size_fields"):
                reasons.append("local/size fields")
            if (
                not is_pure_prism_policy
                and surface_mesh_options.hmin is not None
                and (
                    raw_mesh_options.get("hmin") is not None
                    or raw_mesh_options.get("minimum_element_size") is not None
                )
            ):
                reasons.append("minimum element size")
            if raw_mesh_options.get("recombine") is True:
                reasons.append("recombine")
        for name, active in (
            ("local/size fields", bool(surface_mesh_options.size_fields)),
            ("boundary layers", surface_mesh_options.boundary_layer_count is not None),
            ("optimizer", surface_mesh_options.optimize is not None),
            ("periodic pairs", bool(surface_mesh_options.periodic_pair_ids)),
            (
                "layer count",
                (
                    surface_mesh_options.through_thickness_elements is not None
                    and surface_mesh_options.through_thickness_elements < 1
                )
                if is_pure_prism_policy
                else surface_mesh_options.through_thickness_elements not in (None, 1, 2, 3),
            ),
            ("non-fixed distribution", surface_mesh_options.through_thickness_distribution not in (None, "fixed")),
            ("graded distribution", surface_mesh_options.through_thickness_element_ratio not in (None, 1.0)),
            ("symmetric distribution", surface_mesh_options.through_thickness_symmetric),
            ("non-triangular sweep face", surface_mesh_options.sweep_face_meshing not in (None, "triangular")),
            ("2D algorithm", (not is_pure_prism_policy) and surface_mesh_options.algorithm_2d != 6),
            ("3D algorithm", (not is_pure_prism_policy) and surface_mesh_options.algorithm_3d != 1),
        ):
            if active:
                reasons.append(name)
        if reasons:
            raise ValueError(
                "qualified mixed shared-domain route rejects: " + ", ".join(reasons)
            )
    if coaxial_swept_v3_direct:
        coaxial_reasons: list[str] = []
        raw_mesh_options = (
            mesh_workflow.get("mesh_options", {})
            if isinstance(mesh_workflow, Mapping)
            else {}
        )
        if object_regions:
            coaxial_reasons.append("object/conformal regions")
        if hints.order != 1:
            coaxial_reasons.append("element order")
        if isinstance(raw_mesh_options, Mapping) and raw_mesh_options.get("recombine") is True:
            coaxial_reasons.append("recombine")
        has_coaxial_size_fields = (
            (
                isinstance(raw_mesh_options, Mapping)
                and bool(
                    raw_mesh_options.get("size_fields")
                    or raw_mesh_options.get("lower_bound_fields")
                )
            )
            or bool(surface_mesh_options.size_fields)
            or bool(surface_mesh_options.lower_bound_fields)
            or any(
                bool(recipe.size_fields) or bool(recipe.operations)
                for recipe in (per_object_recipes or {}).values()
            )
            or (
                isinstance(mesh_workflow, Mapping)
                and any(
                    isinstance(entry, Mapping)
                    and bool(entry.get("size_fields") or entry.get("lower_bound_fields"))
                    for entry in (mesh_workflow.get("per_geometry") or [])
                )
            )
        )
        for name, active in (
            ("local/size fields", has_coaxial_size_fields),
            ("boundary layers", surface_mesh_options.boundary_layer_count is not None),
            ("optimizer", surface_mesh_options.optimize not in (None, "Gmsh")),
            ("periodic pairs", bool(surface_mesh_options.periodic_pair_ids)),
            ("non-triangular sweep face", surface_mesh_options.sweep_face_meshing not in (None, "triangular")),
            ("2D algorithm", surface_mesh_options.algorithm_2d != 6),
            ("3D algorithm", surface_mesh_options.algorithm_3d not in (1, 10)),
        ):
            if active:
                coaxial_reasons.append(name)
        if coaxial_reasons:
            raise ValueError(
                "coaxial swept frustum stack v3 route rejects: " + ", ".join(coaxial_reasons)
            )
    swept_hex_shared_geo_direct = (
        not multi_object_mixed_occ_direct
        and len(geometries) == 1
        and single_unwrapped_box is not None
        and airbox is not None
        and surface_mesh_options.mesh_strategy == "swept_hex"
    )
    pure_prism_shared_geo_direct = (
        not multi_object_mixed_occ_direct
        and len(geometries) == 1
        and isinstance(geometries[0], Box)
        and airbox is not None
        and surface_mesh_options.mesh_strategy == "swept_prism"
        and is_pure_prism_policy
    )
    mixed_shared_geo_direct = (
        not multi_object_mixed_occ_direct
        and len(geometries) == 1
        and isinstance(geometries[0], Box)
        and airbox is not None
        and surface_mesh_options.mesh_strategy == "swept_prism"
        and not pure_prism_shared_geo_direct
    )
    ring_shared_geo_direct = (
        len(geometries) == 1
        and _is_box_cylinder_ring(geometries[0])
        and airbox is not None
        and surface_mesh_options.mesh_strategy
        in {"thin_film_tetrahedral", "swept_prism"}
        and not per_object_recipes
        and not object_regions
    )
    box_layered_geo_direct = (
        len(geometries) == 1 and isinstance(geometries[0], Box)
        and airbox is not None
        and str(airbox.grading_mode).strip().lower() in {"geometric", "auto", "default"}
        and surface_mesh_options.mesh_strategy == "thin_film_tetrahedral"
        and not per_object_recipes and not object_regions
        # Layered GEO supports exact-cell periodic airboxes and strictly
        # containing lateral+vertical airboxes around a single Box.
        and _layered_box_airbox_bounds(geometries[0], airbox) is not None
    )
    if box_layered_geo_direct and airbox is not None and str(airbox.grading_mode).strip().lower() in {"auto", "default"}:
        airbox = _dc_replace(airbox, grading_mode="geometric")
    single_geometry_occ_direct = (
        coaxial_swept_v3_direct
        or swept_hex_shared_geo_direct
        or pure_prism_shared_geo_direct
        or mixed_shared_geo_direct
        or ring_shared_geo_direct
        or box_layered_geo_direct
    )
    if (
        isinstance(mesh_workflow, Mapping)
        and bool(mesh_workflow.get("single_geometry_occ_direct")) is True
    ):
        single_geometry_occ_direct = (
            len(geometries) == 1 and _imported_source(geometries[0]) is None
            and not conformal_object_regions and not needs_woodpile_occ
            and not needs_cad
        )

    bounds_by_name: dict[str, tuple] = {}
    fallbacks_triggered: list[str] = []
    surface_trimesh_kwargs = _surface_trimesh_kwargs_from_mesh_options(surface_mesh_options)
    conformal_occ_direct = False
    if not single_geometry_occ_direct:
        from ._gmsh_occ import is_occ_compatible

        conformal_occ_direct = (
            is_occ_compatible(geometries, allow_cad_imports=True)
            if geometry_options else is_occ_compatible(geometries)
        )
        if geometry_options and not conformal_occ_direct:
            # Explicit STL sources carry a faceted shape. Never tessellate a
            # CAD body just because another component has no CAD topology.
            if geometry_order == "quadratic" or not all(
                (source := _imported_source(g)) is not None
                and Path(source.source).suffix.lower() == ".stl" for g in geometries
            ):
                raise ValueError(
                    f"geometry_order={geometry_order!r} requires OCC-compatible CAD "
                    "for every shared component"
                )
        if needs_woodpile_occ and not conformal_occ_direct:
            raise ValueError("parametric woodpile requires conformal OCC for all geometries")
        if conformal_object_regions and not conformal_occ_direct:
            raise ValueError(
                "automatic conformal object-region meshing requires OCC-compatible "
                "owner geometries"
            )
    if needs_cad and (not conformal_occ_direct or mixed_v2_direct):
        raise ValueError("CAD selection requires a conformal OCC mesh for all geometries")
    with tempfile.TemporaryDirectory(prefix="fullmag-fem-domain-components-") as tmp_dir:
        component_descriptors: list[ComponentDescriptor] = []
        stl_measurements: list[MeshOperationStatus] = []
        trimesh_module: object | None = None

        def _prepare_component_descriptors() -> object:
            nonlocal trimesh_module
            if component_descriptors:
                if trimesh_module is None:
                    trimesh_module = _import_trimesh()
                return trimesh_module
            trimesh_module = _import_trimesh()
            for geometry in geometries:
                comp_mesh = _geometry_to_trimesh(
                    geometry,
                    trimesh_module,
                    **_surface_trimesh_kwargs_for_geometry(
                        geometry,
                        surface_trimesh_kwargs,
                        mesh_workflow,
                        owner_geometry_names=tuple(
                            candidate.geometry_name for candidate in geometries
                        ),
                    ),
                )
                source = _imported_source(geometry)
                if source is None:
                    comp_mesh = _sanitize_surface_mesh_for_stl_export(comp_mesh)
                else:
                    if source.volume == "surface":
                        raise StlTopologyError(
                            "ImportedGeometry(volume='surface') is a surface_preview_mesh "
                            "with solver_eligible=False. Use volume='full' for FEM."
                        )
                    try:
                        details = stl_summary(
                            np.asarray(comp_mesh.triangles), source.scale,
                            owner=geometry.geometry_name, limit=32,
                        )
                    except ValueError as exc:
                        raise StlTopologyError(
                            f"Invalid closed STL shell topology for '{geometry.geometry_name}': {exc}"
                        ) from exc
                    stl_measurements.append(MeshOperationStatus(
                        kind="stl_shells",
                        scope=(geometry_object_ids or {}).get(geometry.geometry_name, geometry.geometry_name),
                        requested=True, status="applied", actual_method="closed_shell_containment",
                        details=details,
                    ))
                verts = np.asarray(comp_mesh.vertices)
                b_min = tuple(float(v) for v in verts.min(axis=0))
                b_max = tuple(float(v) for v in verts.max(axis=0))
                bounds_by_name[geometry.geometry_name] = (b_min, b_max)
                comp_path = Path(tmp_dir) / f"{geometry.geometry_name}.stl"
                _export_surface_for_gmsh(comp_mesh, comp_path)
                component_descriptors.append(
                    ComponentDescriptor(
                        geometry_name=geometry.geometry_name,
                        stl_path=comp_path,
                        bounds_min=b_min,
                        bounds_max=b_max,
                    )
                )
            return trimesh_module

        if not single_geometry_occ_direct and not conformal_occ_direct:
            try:
                _prepare_component_descriptors()
            except Exception as exc:
                if len(geometries) == 1 and _imported_source(geometries[0]) is None:
                    single_geometry_occ_direct = True
                    fallbacks_triggered.append("component_surface_prep_failed")
                    emit_progress(
                        "Shared-domain surface preparation failed "
                        f"({exc!r}); falling back to direct OCC meshing for the single geometry"
                    )
                else:
                    raise

        if single_geometry_occ_direct or conformal_occ_direct:
            for geometry in geometries:
                bounds_min, bounds_max = geometry_bounds(geometry)
                if bounds_min is None or bounds_max is None:
                    continue
                bounds_by_name[geometry.geometry_name] = (
                    tuple(float(value) for value in bounds_min),
                    tuple(float(value) for value in bounds_max),
                )
        size_field_default_hmax = _shared_domain_size_field_default_hmax(hints, airbox)
        airbox_bounds = _rectangular_airbox_bounds_from_options(airbox, bounds_by_name)
        mesh_options = _mesh_options_from_runtime_metadata(
            mesh_workflow,
            geometries=geometries,
            default_hmax=size_field_default_hmax,
            bounds_by_name=bounds_by_name,
            airbox_bounds=airbox_bounds,
            component_aware=True,
            per_object_recipes=per_object_recipes,
            object_regions=object_regions,
        )
        if per_object_recipes:
            _policy = assembly_policy if assembly_policy is not None else SharedMeshAssemblyPolicy()
            recipe_fields = _resolve_per_object_mesh_options(
                geometries,
                per_object_recipes,
                _policy,
                default_hmax=size_field_default_hmax,
                bounds_by_name=bounds_by_name,
                component_aware=True,
            )
            if recipe_fields:
                mesh_options = _dc_replace(
                    mesh_options,
                    size_fields=recipe_fields + list(mesh_options.size_fields),
                )
        mesh_options = _fresh_scoped_layer_plane_attempt_options(mesh_options)
        scoped_layer_partitioned_geo = False
        scoped_thin_film_box = (
            len(geometries) == 1
            and isinstance(geometries[0], Box)
            and mesh_options.mesh_strategy == "thin_film_tetrahedral"
            and airbox is not None
            and _has_component_scoped_size_fields(mesh_options)
        )
        scoped_ring_layers = (
            ring_shared_geo_direct
            and _has_component_scoped_size_fields(mesh_options)
            and _supports_scoped_layer_partitioned_box(
                geometries[0],
                airbox=airbox,
            )
        )
        if scoped_thin_film_box or scoped_ring_layers:
            if not _supports_scoped_layer_partitioned_box(
                geometries[0],
                airbox=airbox,
            ):
                raise ValueError(
                    f"{THIN_FILM_SCOPED_LAYER_PARTITION_UNSUPPORTED}: "
                    f"{THIN_FILM_SCOPED_LAYER_PARTITION_UNSUPPORTED_REASON}"
                )
            scoped_layer_partitioned_geo = True
            if scoped_thin_film_box:
                box_layered_geo_direct = True
            single_geometry_occ_direct = True
        effective_airbox_target, effective_per_object_targets = _resolve_effective_shared_domain_targets(
            geometries,
            hints,
            airbox=airbox,
            mesh_workflow=mesh_workflow,
            per_object_recipes=per_object_recipes,
        )
        used_size_field_kinds = _unique_size_field_kinds(list(mesh_options.size_fields))
        if needs_cad and ("CadSelection" not in used_size_field_kinds or single_geometry_occ_direct):
            raise ValueError("CAD selection did not resolve on the shared conformal OCC route")
        if geometry_options and (
            mixed_v2_direct or coaxial_swept_v3_direct or pure_prism_shared_geo_direct
            or mixed_shared_geo_direct or ring_shared_geo_direct or box_layered_geo_direct
        ):
            raise ValueError(
                f"geometry_order={geometry_order!r} requires free tetrahedral OCC meshing"
            )
        if mixed_v2_direct:
            planned_build_mode = "multi_geometry_geo_mixed_v2"
        elif coaxial_swept_v3_direct:
            planned_build_mode = "coaxial_swept_frustum_stack_v3"
        elif swept_hex_shared_geo_direct:
            planned_build_mode = (
                "swept_hex_mixed_shared_domain"
                if resolved_transition_policy == "pyramid_to_tetrahedra"
                else "swept_hex_pure_shared_domain"
            )
        elif pure_prism_shared_geo_direct:
            planned_build_mode = "pure_prism_extruded_shared_domain"
        elif mixed_shared_geo_direct:
            planned_build_mode = "single_geometry_geo_mixed"
        elif ring_shared_geo_direct:
            planned_build_mode = "single_geometry_geo_ring"
        elif box_layered_geo_direct:
            planned_build_mode = "single_geometry_geo_layered_box"
        elif single_geometry_occ_direct:
            planned_build_mode = "single_geometry_occ"
        elif multi_object_mixed_occ_direct:
            planned_build_mode = "conformal_occ_multi_object_mixed"
        elif conformal_occ_direct:
            planned_build_mode = "conformal_occ"
        else:
            planned_build_mode = "component_aware"
        if planned_build_mode in _AIRBOX_FEATURE_UNSUPPORTED_BUILD_MODES:
            require_no_airbox_feature_refinement(airbox, route=planned_build_mode)
        if (
            airbox is not None
            and airbox.minimum_element_size is None
            and not (mesh_workflow or {}).get("automatic")
            and planned_build_mode in {
                "conformal_occ",
                "conformal_occ_multi_object_mixed",
                "single_geometry_occ",
                "component_aware",
            }
        ):
            # Resolve the grading start before the air policy raises the background size.
            # Do not impose a new lower bound on local refinement or on the body.
            mesh_options = _dc_replace(
                mesh_options,
                _airbox_body_sizes=tuple(
                    (name, float(target["hmax"]))
                    for name, target in effective_per_object_targets.items()
                    if target["hmax"] is not None
                ),
            )
        if planned_build_mode in {
            "conformal_occ",
            "conformal_occ_multi_object_mixed",
            "single_geometry_occ",
        }:
            body_clamp_fields = _study_default_body_clamp_fields(
                geometries,
                hints,
                size_field_default_hmax=size_field_default_hmax,
                per_object_recipes=per_object_recipes,
                existing_fields=mesh_options.size_fields,
                mesh_options=mesh_options,
            )
            thin_film_clamp_fields: list[dict[str, object]] = []
            if len(geometries) > 1 or planned_build_mode == "conformal_occ_multi_object_mixed":
                for geom in geometries:
                    spec = per_geometry_strategies.get(geom.geometry_name)
                    if not spec or spec.get("mesh_strategy") != "thin_film_tetrahedral":
                        continue
                    b_bounds = bounds_by_name.get(geom.geometry_name)
                    if b_bounds is None:
                        continue
                    extents = [
                        abs(float(b_bounds[1][a]) - float(b_bounds[0][a]))
                        for a in range(3)
                    ]
                    positive_extents = [e for e in extents if e > 0.0]
                    if not positive_extents:
                        continue
                    thickness = min(positive_extents)
                    n_tf_layers = max(int(spec.get("through_thickness_elements") or 2), 2)
                    resolved_target = effective_per_object_targets.get(geom.geometry_name, {})
                    body_hmax = _coerce_positive_float(
                        resolved_target.get("hmax")
                        if isinstance(resolved_target, Mapping)
                        else None
                    ) or float(hints.hmax)
                    clamped_h = min(float(body_hmax), thickness / float(n_tf_layers))
                    thin_film_clamp_fields.append(
                        {
                            "kind": "ComponentVolumeConstant",
                            "source": "thin_film_tetrahedral_clamp",
                            "params": {
                                "GeometryName": geom.geometry_name,
                                "VIn": clamped_h,
                            },
                        }
                    )
            if body_clamp_fields or thin_film_clamp_fields:
                mesh_options = _dc_replace(
                    mesh_options,
                    size_fields=body_clamp_fields + thin_film_clamp_fields + list(mesh_options.size_fields),
                )
                used_size_field_kinds = _unique_size_field_kinds(list(mesh_options.size_fields))
        planned_operation_statuses = _build_mesh_operation_statuses(
            geometries,
            mesh_options,
            airbox=airbox,
            build_mode=planned_build_mode,
            fallbacks_triggered=fallbacks_triggered,
            mesh_workflow=mesh_workflow,
        )
        emit_progress_event(
            {
                "kind": "mesh_build_started",
                "shared_domain_build_mode": planned_build_mode,
                "effective_airbox_target": effective_airbox_target,
                "effective_per_object_targets": effective_per_object_targets,
                "used_size_field_kinds": used_size_field_kinds,
                "fallbacks_triggered": fallbacks_triggered,
                "operation_statuses": [
                    status.to_dict() for status in planned_operation_statuses
                ],
                "message": "Preparing shared-domain mesh inputs",
            }
        )
        result: SharedDomainMeshResult | None = None
        build_mode = "component_aware"
        fallback_failure_context: tuple[Exception, Exception | None] | None = None

        def _emit_mesh_build_failed(exc: Exception) -> None:
            for descriptor in [*mesh_options.size_fields, *mesh_options.lower_bound_fields]:
                if isinstance(descriptor, dict):
                    descriptor.pop(_SCOPED_LAYER_PLANE_PROOF_KEY, None)
            payload: dict[str, object] = {
                "kind": "mesh_build_failed",
                "phase": latest_mesh_phase,
                "shared_domain_build_mode": build_mode,
                "effective_airbox_target": effective_airbox_target,
                "effective_per_object_targets": effective_per_object_targets,
                "used_size_field_kinds": used_size_field_kinds,
                "fallbacks_triggered": fallbacks_triggered,
                "rejected_element_types": [
                    dict(element)
                    for element in getattr(exc, "rejected_element_types", [])
                ],
                "operation_statuses": [
                    status.to_dict()
                    for status in _build_mesh_operation_statuses(
                        geometries,
                        mesh_options,
                        airbox=airbox,
                        build_mode=build_mode,
                        fallbacks_triggered=fallbacks_triggered,
                        mesh_workflow=mesh_workflow,
                    )
                ],
                "error": _mesh_build_failure_text(exc),
                "message": "Shared-domain mesh build failed",
            }
            if mixed_shared_geo_direct or ring_shared_geo_direct or box_layered_geo_direct:
                payload["mixed_layer_topology_rejection"] = {
                    "schema_version": "mixed_layer_topology_rejection.v1",
                    "certificate_status": "rejected",
                    "requested_layer_count": int(
                        mesh_options.through_thickness_elements or 0
                    ),
                    "rejection_reason": str(exc),
                }
            emit_progress_event(payload)

        latest_mesh_phase = "preparing_domain"
        try:
            emit_progress_event(
                {
                    "kind": "mesh_build_phase",
                    "phase": latest_mesh_phase,
                    "message": "Preparing shared-domain inputs and mesh size fields",
                }
            )
            if mesh_options.size_fields:
                emit_progress(
                    f"Shared-domain local sizing active ({len(mesh_options.size_fields)} size fields)"
                )

            effective_hmax = (
                max(mixed_v2_hmaxes)
                if mixed_v2_direct and mixed_v2_hmaxes is not None
                else (
                    qualified_mixed_body_hmax
                    if (mixed_shared_geo_direct or pure_prism_shared_geo_direct or swept_hex_shared_geo_direct)
                    and qualified_mixed_body_hmax is not None
                    else float(hints.hmax)
                )
            )
            if (
                len(geometries) == 1
                and (box_layered_geo_direct or ring_shared_geo_direct)
            ):
                # Exact-layer Box/ring generation also uses hmax as its body
                # upper field. Resolve it from the same owner target recorded
                # in the build report; FEM.hmax is only the fallback. A whole-
                # owner ComponentVolumeConstant can additionally raise that
                # target when the manual field program is the owner policy.
                geometry = geometries[0]
                resolved_target = effective_per_object_targets.get(
                    geometry.geometry_name, {}
                )
                resolved_body_hmax = _coerce_positive_float(
                    resolved_target.get("hmax")
                    if isinstance(resolved_target, Mapping)
                    else None
                )
                owner_hmax_candidates = [
                    resolved_body_hmax
                    if resolved_body_hmax is not None
                    else float(hints.hmax)
                ]
                owner_aliases = set(_geometry_name_aliases(geometry.geometry_name))
                for field in mesh_options.size_fields:
                    if not isinstance(field, Mapping):
                        continue
                    if field.get("kind") != "ComponentVolumeConstant":
                        continue
                    params = field.get("params")
                    if not isinstance(params, Mapping):
                        continue
                    owner = params.get("GeometryName")
                    if not isinstance(owner, str) or owner.strip() not in owner_aliases:
                        continue
                    owner_field_hmax = _coerce_positive_float(params.get("VIn"))
                    if owner_field_hmax is not None:
                        owner_hmax_candidates.append(owner_field_hmax)
                effective_hmax = max(owner_hmax_candidates)
            if (
                not (
                    mixed_v2_direct
                    or coaxial_swept_v3_direct
                    or swept_hex_shared_geo_direct
                    or pure_prism_shared_geo_direct
                    or mixed_shared_geo_direct
                    or ring_shared_geo_direct
                    or box_layered_geo_direct
                )
                and airbox is not None
                and airbox.maximum_element_size is not None
                and float(airbox.maximum_element_size) > effective_hmax
            ):
                effective_hmax = float(airbox.maximum_element_size)
            if not (
                mixed_v2_direct
                or coaxial_swept_v3_direct
                or swept_hex_shared_geo_direct
                or pure_prism_shared_geo_direct
                or mixed_shared_geo_direct
                or ring_shared_geo_direct
                or box_layered_geo_direct
            ):
                for field in mesh_options.size_fields:
                    vin = field.get("params", {}).get("VIn") if isinstance(field.get("params"), dict) else None
                    if isinstance(vin, (int, float)) and float(vin) > effective_hmax:
                        effective_hmax = float(vin)
                if (
                    airbox is not None
                    and (study_universe or {}).get("airbox_growth_rate") is not None
                    # Automatic sizing uses the rate in its own size fields.
                    and not (mesh_workflow or {}).get("automatic")
                ):
                    _warn_if_air_cannot_grow(airbox, effective_hmax, mesh_options, geometries)

            latest_mesh_phase = "meshing"
            if mixed_v2_direct:
                assert mixed_v2_components is not None
                assert mixed_v2_hmaxes is not None
                assert mixed_v2_layers is not None
                build_mode = "multi_geometry_geo_mixed_v2"
                emit_progress_event(
                    {
                        "kind": "mesh_build_phase",
                        "phase": "meshing",
                        "message": (
                            "Generating shared-domain mixed-P1 mesh for Box prism "
                            "and disconnected annulus tetrahedra"
                        ),
                    }
                )
                box, ring_geometry, outer, inner, offset = mixed_v2_components
                # The v2 route consumes only the deterministic body targets;
                # generated background fields would change the certified
                # topology and are therefore rejected before this point.
                mixed_options = _dc_replace(
                    mesh_options,
                    size_fields=[],
                    lower_bound_fields=list(mesh_options.lower_bound_fields),
                )
                mesh = generate_disconnected_mixed_p1_mesh(
                    box,
                    ring_geometry,
                    outer,
                    inner,
                    offset,
                    box_hmax=mixed_v2_hmaxes[0],
                    ring_hmax=mixed_v2_hmaxes[1],
                    n_layers=mixed_v2_layers,
                    airbox=airbox,
                    options=mixed_options,
                )
                box_size = np.asarray(box.size, dtype=np.float64)
                ring_axis = np.asarray(outer.axis, dtype=np.float64)
                ring_center = np.asarray(offset, dtype=np.float64)
                ring_min, ring_max = _mixed_v2_body_aabb(
                    center=ring_center,
                    axis=ring_axis,
                    radius=float(outer.radius),
                    height=float(outer.height),
                )
                box_min = -0.5 * box_size
                box_max = 0.5 * box_size
                body_min = np.minimum(box_min, ring_min)
                body_max = np.maximum(box_max, ring_max)
                separation_components = np.maximum(
                    np.maximum(box_min - ring_max, ring_min - box_max),
                    0.0,
                )
                body_gap = float(np.linalg.norm(separation_components))
                body_volume = float(
                    np.prod(box_size)
                    + math.pi
                    * (float(outer.radius) ** 2 - float(inner.radius) ** 2)
                    * float(outer.height)
                )
                air_size = (
                    (body_max - body_min) * float(airbox.padding_factor)
                    if airbox.size is None
                    else np.asarray(airbox.size, dtype=np.float64)
                )
                air_center = (
                    np.zeros(3, dtype=np.float64)
                    if airbox.center is None
                    else np.asarray(airbox.center, dtype=np.float64)
                )
                air_min = air_center - 0.5 * air_size
                air_max = air_center + 0.5 * air_size
                if body_material_fields is None:
                    raise ValueError(
                        "mixed_v2_material_fields_missing: every magnetic body "
                        "requires explicit body-owned FEM coefficients"
                    )
                box_object_id = str(
                    (geometry_object_ids or {}).get(box.geometry_name, box.geometry_name)
                )
                ring_object_id = str(
                    (geometry_object_ids or {}).get(
                        ring_geometry.geometry_name,
                        ring_geometry.geometry_name,
                    )
                )
                material_fields_by_object: dict[str, Mapping[str, object]] = {}
                for geometry, object_id in (
                    (box, box_object_id),
                    (ring_geometry, ring_object_id),
                ):
                    fields = body_material_fields.get(geometry.geometry_name)
                    if not isinstance(fields, Mapping):
                        raise ValueError(
                            "mixed_v2_material_fields_missing: "
                            f"geometry {geometry.geometry_name!r} has no field payload"
                        )
                    material_fields_by_object[object_id] = dict(fields)
                requested_axis = (
                    {"x": 0, "y": 1, "z": 2}.get(str(mixed_options.sweep_direction))
                    if mixed_options.sweep_direction != "auto"
                    else int(np.argmin(box_size))
                )
                if requested_axis is None:
                    requested_axis = int(np.argmin(box_size))
                shell_thickness_m, _shell_target_m = (
                    _mixed_v2_transition_shell_parameters_m(
                        box_size_m=box_size,
                        airbox_size_m=air_size,
                        gap_m=body_gap,
                        box_hmax_m=mixed_v2_hmaxes[0],
                        ring_hmax_m=mixed_v2_hmaxes[1],
                        airbox=airbox,
                    )
                )
                mesh = attach_disconnected_mixed_p1_certificate_v2(
                    mesh,
                    body_object_ids=(box_object_id, ring_object_id),
                    body_bounds_min_m=tuple(float(value) for value in body_min),
                    body_bounds_max_m=tuple(float(value) for value in body_max),
                    expected_magnetic_volume_m3=body_volume,
                    airbox_bounds_min_m=tuple(float(value) for value in air_min),
                    airbox_bounds_max_m=tuple(float(value) for value in air_max),
                    requested_axis=int(requested_axis),
                    requested_layers=mixed_v2_layers,
                    requested_direction=mixed_options.sweep_direction,
                    body_gap_m=body_gap,
                    transition_shell_thickness_m=shell_thickness_m,
                    body_material_fields=material_fields_by_object,
                    requested_algorithm_3d=int(mixed_options.algorithm_3d),
                    transition_algorithm_3d=1,
                    tetrahedral_algorithm_3d=int(mixed_options.algorithm_3d),
                    optimizer=mixed_options.optimize,
                    optimizer_iterations=(
                        int(mixed_options.optimize_iters)
                        if mixed_options.optimize is not None
                        else 0
                    ),
                )
            elif coaxial_swept_v3_direct:
                assert coaxial_stack is not None
                specs, stack_center_xy, _coaxial_markers = coaxial_stack
                build_mode = "coaxial_swept_frustum_stack_v3"
                emit_progress_event(
                    {
                        "kind": "mesh_build_phase",
                        "phase": "meshing",
                        "message": "Generating certified swept-prism coaxial frustum/cylinder v3 mesh",
                    }
                )
                stack_hmax_candidates = [float(hints.hmax)]
                raw_coaxial_mesh_options = (
                    mesh_workflow.get("mesh_options", {})
                    if isinstance(mesh_workflow, Mapping)
                    else {}
                )
                if isinstance(raw_coaxial_mesh_options, Mapping):
                    for key in ("hmax", "maximum_element_size"):
                        mo_hmax = _coerce_positive_float(raw_coaxial_mesh_options.get(key))
                        if mo_hmax is not None:
                            stack_hmax_candidates.append(float(mo_hmax))
                for geom in geometries:
                    recipe = (per_object_recipes or {}).get(geom.geometry_name)
                    if recipe is not None:
                        if recipe.hmax is not None:
                            stack_hmax_candidates.append(float(recipe.hmax))
                        elif recipe.maximum_element_size is not None:
                            stack_hmax_candidates.append(float(recipe.maximum_element_size))
                coaxial_per_geo = _resolve_coaxial_per_geometry_map(
                    mesh_workflow,
                    geometries,
                    geometry_object_ids,
                )
                for pg_entry in coaxial_per_geo.values():
                    pg_hmax = (
                        pg_entry.get("hmax")
                        if pg_entry.get("hmax") is not None
                        else pg_entry.get("maximum_element_size")
                    )
                    if pg_hmax is not None:
                        stack_hmax_candidates.append(float(pg_hmax))
                coaxial_hmax = min(stack_hmax_candidates)
                requested_sweep_direction = mesh_options.sweep_direction
                if requested_sweep_direction in (None, "auto"):
                    mag_geoms = [
                        g
                        for g in geometries
                        if not body_material_fields or g.geometry_name in body_material_fields
                    ]
                    body_dirs: set[str] = set()
                    for geom in mag_geoms:
                        recipe = (per_object_recipes or {}).get(geom.geometry_name)
                        pg = coaxial_per_geo.get(geom.geometry_name)
                        raw_dir = (
                            recipe.sweep_direction
                            if recipe is not None and recipe.sweep_direction is not None
                            else (
                                pg.get("sweep_direction")
                                if pg is not None and pg.get("sweep_direction") is not None
                                else None
                            )
                        )
                        if isinstance(raw_dir, str) and raw_dir not in ("", "auto"):
                            body_dirs.add(raw_dir)
                    if len(body_dirs) > 1:
                        raise ValueError(
                            "coaxial swept frustum stack v3 route rejects conflicting "
                            f"per-body sweep_direction values: {sorted(body_dirs)}"
                        )
                    if len(body_dirs) == 1:
                        requested_sweep_direction = next(iter(body_dirs))
                coaxial_options = _dc_replace(
                    mesh_options,
                    size_fields=[],
                    lower_bound_fields=[],
                )
                mesh = generate_swept_frustum_stack_mesh(
                    specs,
                    hmax=coaxial_hmax,
                    center_xy=stack_center_xy,
                    airbox=airbox,
                    options=coaxial_options,
                    requested_direction=requested_sweep_direction or "z",
                )
            elif pure_prism_shared_geo_direct:
                build_mode = "pure_prism_extruded_shared_domain"
                emit_progress_event(
                    {
                        "kind": "mesh_build_phase",
                        "phase": "meshing",
                        "message": "Generating pure-prism extruded shared-domain mesh",
                    }
                )
                emit_progress(
                    "Single-geometry pure-prism extruded shared-domain mesh path selected"
                )
                box_geom = geometries[0]
                assert isinstance(box_geom, Box)
                box_dims = tuple(float(value) for value in box_geom.size)
                default_thin_axis = int(
                    np.argmin(np.asarray(box_dims, dtype=np.float64))
                )
                pure_prism_options = _dc_replace(
                    mesh_options,
                    size_fields=[],
                    lower_bound_fields=[],
                )
                mesh = generate_pure_prism_box_airbox_mesh(
                    box_dims,
                    hmax=effective_hmax,
                    n_layers=int(pure_prism_options.through_thickness_elements or 1),
                    airbox=airbox,
                    thin_axis=default_thin_axis,
                    order=hints.order,
                    options=pure_prism_options,
                    geometry_name=box_geom.geometry_name,
                    requested_direction=pure_prism_options.sweep_direction,
                )
            elif swept_hex_shared_geo_direct:
                assert single_unwrapped_box is not None
                box_geom = geometries[0]
                box_dims = tuple(float(v) for v in single_unwrapped_box.size)
                default_thin_axis = int(np.argmin(np.asarray(box_dims, dtype=np.float64)))
                hex_policy = (
                    "pyramid_to_tetrahedra"
                    if resolved_transition_policy == "pyramid_to_tetrahedra"
                    else "pure_hex"
                )
                build_mode = (
                    "swept_hex_mixed_shared_domain"
                    if hex_policy == "pyramid_to_tetrahedra"
                    else "swept_hex_pure_shared_domain"
                )
                hex_options = _dc_replace(
                    mesh_options,
                    optimize=None,
                    hmin=None if swept_inherited_defaults_adapted else mesh_options.hmin,
                )
                emit_progress_event(
                    {
                        "kind": "mesh_build_phase",
                        "phase": "meshing",
                        "message": f"Generating swept hexahedral ({hex_policy}) shared-domain mesh",
                    }
                )
                mesh = generate_swept_hex_shared_domain_mesh(
                    box_dims,
                    hmax=effective_hmax,
                    n_layers=int(hex_options.through_thickness_elements or 1),
                    airbox=airbox,
                    thin_axis=default_thin_axis,
                    order=hints.order,
                    distribution=hex_options.through_thickness_distribution or "fixed",
                    element_ratio=float(hex_options.through_thickness_element_ratio or 1.0),
                    symmetric=bool(hex_options.through_thickness_symmetric),
                    transition_policy=hex_policy,
                    options=hex_options,
                    geometry_name=box_geom.geometry_name,
                    requested_direction=hex_options.sweep_direction,
                    center=single_unwrapped_box_center,
                )
            elif single_geometry_occ_direct:
                build_mode = (
                    "single_geometry_geo_mixed"
                    if mixed_shared_geo_direct
                    else (
                        "single_geometry_geo_ring"
                        if ring_shared_geo_direct
                        else ("single_geometry_geo_layered_box" if box_layered_geo_direct else "single_geometry_occ")
                    )
                )
                emit_progress_event(
                    {
                        "kind": "mesh_build_phase",
                        "phase": "meshing",
                        "message": (
                            "Generating shared-GEO prism/pyramid/tetrahedron mesh"
                            if mixed_shared_geo_direct
                            else (
                                (
                                    "Generating shared-GEO layer-partitioned ring tetrahedral mesh"
                                    if scoped_ring_layers
                                    else "Generating shared-GEO ring tetrahedral mesh"
                                )
                                if ring_shared_geo_direct
                                else (
                                    "Generating shared-GEO layer-partitioned tetrahedral Box mesh"
                                    if scoped_layer_partitioned_geo
                                    else (
                                        "Generating shared-GEO layered Box tetrahedral mesh"
                                        if box_layered_geo_direct
                                        else "Generating direct OCC 3D tetrahedral mesh"
                                    )
                                )
                            )
                        ),
                    }
                )
                emit_progress(
                    "Single-geometry shared-GEO mixed mesh path selected"
                    if mixed_shared_geo_direct
                    else (
                        (
                            "Single-geometry shared-GEO layer-partitioned ring mesh path selected"
                            if scoped_ring_layers
                            else "Single-geometry shared-GEO ring mesh path selected"
                        )
                        if ring_shared_geo_direct
                        else (
                            "Single-geometry shared-GEO layer-partitioned Box mesh path selected"
                            if scoped_layer_partitioned_geo
                            else (
                                "Single-geometry layered Box mesh path selected"
                                if box_layered_geo_direct
                                else "Single-geometry OCC mesh path selected (skipping STL component import)"
                            )
                        )
                    )
                )
                effective_single_options = (
                    _dc_replace(
                        mesh_options,
                        optimize=None,
                        hmin=None,
                        algorithm_2d=6,
                        algorithm_3d=1,
                        through_thickness_distribution=(
                            "fixed"
                            if mesh_options.through_thickness_distribution == "uniform"
                            else mesh_options.through_thickness_distribution
                        ),
                    )
                    if mixed_shared_geo_direct and swept_inherited_defaults_adapted
                    else mesh_options
                )
                mesh = generate_mesh(
                    geometries[0],
                    hmax=effective_hmax,
                    order=hints.order,
                    airbox=airbox,
                    options=effective_single_options,
                    **geometry_options,
                )
            else:
                # Decide between native OCC-conformal pipeline or single-pass STL pipeline
                from ._gmsh_occ import generate_shared_domain_mesh_via_occ

                try:
                    if conformal_occ_direct:
                        occ_sweep_specs: dict[str, dict[str, object]] | None = None
                        if multi_object_mixed_occ_direct:
                            build_mode = "conformal_occ_multi_object_mixed"
                            occ_sweep_specs = {}
                            min_swept_spacing: float | None = None
                            for geom in geometries:
                                spec = dict(per_geometry_strategies[geom.geometry_name])
                                resolved_target = effective_per_object_targets.get(
                                    geom.geometry_name, {}
                                )
                                body_hmax = _coerce_positive_float(
                                    resolved_target.get("hmax")
                                    if isinstance(resolved_target, Mapping)
                                    else None
                                ) or float(hints.hmax)
                                spec["hmax"] = float(body_hmax)
                                occ_sweep_specs[geom.geometry_name] = spec
                                if spec.get("mesh_strategy") in {"swept_hex", "swept_prism"}:
                                    b_bounds = bounds_by_name.get(geom.geometry_name)
                                    if b_bounds is not None:
                                        extents = [
                                            abs(float(b_bounds[1][a]) - float(b_bounds[0][a]))
                                            for a in range(3)
                                            if abs(float(b_bounds[1][a]) - float(b_bounds[0][a])) > 0.0
                                        ]
                                        if extents:
                                            n_lay = max(1, int(spec.get("through_thickness_elements") or 1))
                                            layer_h = min(extents) / float(n_lay)
                                            cand_h = min(float(body_hmax), layer_h)
                                            min_swept_spacing = (
                                                cand_h
                                                if min_swept_spacing is None
                                                else min(min_swept_spacing, cand_h)
                                            )
                            occ_opts_overrides: dict[str, object] = {
                                "algorithm_3d": 1,
                                "optimize": None,
                            }
                            if (
                                mesh_options.hmin is not None
                                and min_swept_spacing is not None
                                and float(mesh_options.hmin) > min_swept_spacing
                            ):
                                occ_opts_overrides["hmin"] = min_swept_spacing
                                swept_inherited_defaults_adapted = True
                            if mesh_options.optimize is not None or mesh_options.algorithm_3d != 1:
                                swept_inherited_defaults_adapted = True
                            mesh_options = _dc_replace(mesh_options, **occ_opts_overrides)
                            emit_progress_event(
                                {
                                    "kind": "mesh_build_phase",
                                    "phase": "meshing",
                                    "message": "Generating native OCC-conformal multi-object mixed mesh",
                                }
                            )
                        else:
                            build_mode = "conformal_occ"
                            emit_progress_event(
                                {
                                    "kind": "mesh_build_phase",
                                    "phase": "meshing",
                                    "message": "Generating native OCC-conformal 3D tetrahedral mesh",
                                }
                            )
                        attempted_algorithms = {int(mesh_options.algorithm_3d)}
                        attempt_index = 0
                        while True:
                            attempt_index += 1
                            current_algorithm_name = _conformal_occ_algorithm_name(
                                int(mesh_options.algorithm_3d)
                            )
                            emit_progress(
                                f"Conformal OCC mesh attempt {attempt_index} started with "
                                f"{current_algorithm_name} (progress is indeterminate)"
                            )
                            emit_progress_event(
                                {
                                    "kind": "mesh_build_phase",
                                    "phase": "meshing",
                                    "attempt_index": attempt_index,
                                    "algorithm_3d": current_algorithm_name,
                                    "attempt_status": "active",
                                    "progress_kind": "indeterminate",
                                    "progress_label": (
                                        f"Attempt {attempt_index} — {current_algorithm_name} — "
                                        "progress indeterminate"
                                    ),
                                    "message": (
                                        f"Conformal OCC mesh attempt {attempt_index} started "
                                        f"with {current_algorithm_name}"
                                    ),
                                }
                            )
                            try:
                                result = generate_shared_domain_mesh_via_occ(
                                    geometries,
                                    hmax=effective_hmax,
                                    order=hints.order,
                                    airbox=airbox,
                                    options=mesh_options,
                                    object_regions=object_regions,
                                    per_geometry_sweep_specs=occ_sweep_specs,
                                    **geometry_options,
                                    **(dict(cad_object_ids=dict(geometry_object_ids or {}),
                                            cad_materials=(mesh_workflow or {}).get("geometry_material_ids"),
                                            cad_targets=effective_per_object_targets) if needs_cad else {}),
                                )
                                result.mesh.validate_strict(
                                    require_positive_orientation=True,
                                    eps_volume=_execution_mesh_volume_epsilon(result.mesh),
                                    # OCC returns MeshData coordinates in SI metres.
                                    _evidence_coordinate_scale_to_m=1.0,
                                )
                                if result.local_slivers_optimized:
                                    fallbacks_triggered.append("conformal_occ_local_tet_optimization")
                                emit_progress_event(
                                    {
                                        "kind": "mesh_build_phase",
                                        "phase": "meshing",
                                        "attempt_index": attempt_index,
                                        "algorithm_3d": current_algorithm_name,
                                        "attempt_status": "completed",
                                        "progress_kind": "indeterminate",
                                        "progress_label": (
                                            f"Attempt {attempt_index} — {current_algorithm_name} — "
                                            "completed"
                                        ),
                                        "message": (
                                            f"Conformal OCC mesh attempt {attempt_index} completed "
                                            f"with {current_algorithm_name}"
                                        ),
                                    }
                                )
                                break
                            except ValueError as exc:
                                retry = (
                                    _conformal_occ_degenerate_retry(
                                        mesh_options,
                                        attempted_algorithms,
                                    )
                                    if (
                                        not multi_object_mixed_occ_direct
                                        and "degenerate" in str(exc)
                                        and "Jacobian" in str(exc)
                                    )
                                    else None
                                )
                                if retry is None:
                                    raise
                                retry_algorithm, _retry_message, retry_marker = retry
                                if retry_algorithm in attempted_algorithms:
                                    raise
                                emit_progress_event(
                                    {
                                        "kind": "mesh_build_phase",
                                        "phase": "meshing",
                                        "attempt_index": attempt_index,
                                        "algorithm_3d": current_algorithm_name,
                                        "attempt_status": "failed_recoverable",
                                        "attempt_failure_reason": str(exc),
                                        "next_algorithm_3d": _conformal_occ_algorithm_name(
                                            retry_algorithm
                                        ),
                                        "progress_kind": "indeterminate",
                                        "progress_label": (
                                            f"Attempt {attempt_index} — {current_algorithm_name} — "
                                            "failed; retrying"
                                        ),
                                        "message": (
                                            f"Conformal OCC mesh attempt {attempt_index} failed "
                                            f"with {current_algorithm_name}; retrying with "
                                            f"{_conformal_occ_algorithm_name(retry_algorithm)}"
                                        ),
                                    }
                                )
                                emit_progress(
                                    f"Conformal OCC mesh attempt {attempt_index} failed "
                                    f"({current_algorithm_name}: {exc}); "
                                    f"starting attempt {attempt_index + 1} with "
                                    f"{_conformal_occ_algorithm_name(retry_algorithm)}"
                                )
                                fallbacks_triggered.append(retry_marker)
                                attempted_algorithms.add(retry_algorithm)
                                mesh_options = _dc_replace(
                                    mesh_options,
                                    algorithm_3d=retry_algorithm,
                                )
                        mesh = result.mesh
                        emit_progress(
                            f"Conformal OCC mesh: geometry→volume mapping established for "
                            f"{len(result.component_volume_tags)} components"
                        )
                    else:
                        build_mode = "component_aware"
                        emit_progress_event(
                            {
                                "kind": "mesh_build_phase",
                                "phase": "meshing",
                                "message": "Generating component-aware 3D tetrahedral mesh",
                            }
                        )
                        result = generate_shared_domain_mesh_from_components(
                            component_descriptors,
                            hmax=effective_hmax,
                            order=hints.order,
                            airbox=airbox,
                            options=mesh_options,
                            **geometry_options,
                        )
                        mesh = result.mesh
                        emit_progress(
                            f"Component-aware mesh: geometry→volume mapping established for "
                            f"{len(result.component_volume_tags)} components"
                        )
                except Exception as primary_exc:
                    if isinstance(primary_exc, StlTopologyError):
                        raise
                    if (geometry_options or conformal_object_regions or needs_woodpile_occ or needs_cad
                            or build_mode == "conformal_occ_multi_object_mixed"):
                        raise
                    initial_primary_error = primary_exc
                    component_fallback_error: Exception | None = None
                    # If conformal OCC failed, fall back safely to component-aware STL mesh
                    if build_mode == "conformal_occ":
                        build_mode = "component_aware"
                        fallbacks_triggered.append("conformal_occ_failed")
                        emit_progress(
                            f"Conformal OCC mesh failed ({primary_exc!r}), falling back to STL component-aware mesh"
                        )
                        try:
                            _prepare_component_descriptors()
                            result = generate_shared_domain_mesh_from_components(
                                component_descriptors,
                                hmax=effective_hmax,
                                order=hints.order,
                                airbox=airbox,
                                options=mesh_options,
                            )
                            mesh = result.mesh
                            emit_progress(
                                f"Component-aware mesh: geometry→volume mapping established for "
                                f"{len(result.component_volume_tags)} components"
                            )
                            primary_exc = None  # successfully recovered!
                        except Exception as stl_exc:
                            if isinstance(stl_exc, StlTopologyError):
                                raise
                            component_fallback_error = stl_exc
                            primary_exc = stl_exc

                    if primary_exc is not None:
                        _reject_anonymous_import_fallback(geometries, primary_exc)
                        fallback_failure_context = (
                            initial_primary_error,
                            component_fallback_error,
                        )
                        build_mode = "concatenated_stl_fallback"
                        fallbacks_triggered.append("component_aware_import_failed")
                        emit_progress(
                            f"Component-aware mesh failed ({primary_exc!r}), falling back to concatenated STL"
                        )
                        # Rebuild mesh options for the non-component STL path so local
                        # refinement fields do not depend on recovered component tags.
                        # This preserves per-object hmax behavior (Box/Bounds thresholds)
                        # even when component-aware tagging fails.
                        air_body_sizes = mesh_options._airbox_body_sizes
                        mesh_options = _mesh_options_from_runtime_metadata(
                            mesh_workflow,
                            geometries=geometries,
                            default_hmax=size_field_default_hmax,
                            bounds_by_name=bounds_by_name,
                            airbox_bounds=airbox_bounds,
                            component_aware=False,
                            per_object_recipes=per_object_recipes,
                            object_regions=object_regions,
                        )
                        if per_object_recipes:
                            _policy = (
                                assembly_policy if assembly_policy is not None else SharedMeshAssemblyPolicy()
                            )
                            recipe_fields = _resolve_per_object_mesh_options(
                                geometries,
                                per_object_recipes,
                                _policy,
                                default_hmax=size_field_default_hmax,
                                bounds_by_name=bounds_by_name,
                                component_aware=False,
                            )
                            if recipe_fields:
                                mesh_options = _dc_replace(
                                    mesh_options,
                                    size_fields=recipe_fields + list(mesh_options.size_fields),
                                )
                        used_size_field_kinds = _unique_size_field_kinds(list(mesh_options.size_fields))
                        if mesh_options.size_fields:
                            emit_progress(
                                f"Fallback local sizing active ({len(mesh_options.size_fields)} size fields)"
                            )
                        trimesh = _prepare_component_descriptors()
                        component_meshes = [
                            _sanitize_surface_mesh_for_stl_export(
                                _geometry_to_trimesh(
                                    g,
                                    trimesh,
                                    **_surface_trimesh_kwargs_for_geometry(
                                        g,
                                        surface_trimesh_kwargs,
                                        mesh_workflow,
                                        owner_geometry_names=tuple(
                                            candidate.geometry_name
                                            for candidate in geometries
                                        ),
                                    ),
                                )
                            )
                            for g in geometries
                        ]
                        combined_surface = _sanitize_surface_mesh_for_stl_export(
                            trimesh.util.concatenate(component_meshes)
                        )
                        surface_path = Path(tmp_dir) / "shared_domain_surface.stl"
                        _export_surface_for_gmsh(combined_surface, surface_path)
                        if air_body_sizes:
                            # Several bodies are one unnamed surface here, which the mesher
                            # names after the file. Start the air at the smallest body target.
                            mesh_options = _dc_replace(
                                mesh_options,
                                _airbox_body_sizes=(
                                    *air_body_sizes,
                                    (surface_path.stem, min(size for _, size in air_body_sizes)),
                                ),
                            )
                        from .gmsh_bridge import generate_mesh_from_file
                        fallback_geometry_binding = (
                            {"geometry_name": geometries[0].geometry_name}
                            if len(geometries) == 1
                            else {}
                        )
                        mesh = generate_mesh_from_file(
                            surface_path,
                            hmax=effective_hmax,
                            order=hints.order,
                            airbox=airbox,
                            options=mesh_options,
                            **fallback_geometry_binding,
                        )
                        fallback_failure_context = None
        except Exception as exc:
            if fallback_failure_context is not None:
                primary_error, component_fallback_error = fallback_failure_context
                _retain_mesh_fallback_failures(
                    exc,
                    primary_error=primary_error,
                    component_fallback_error=component_fallback_error,
                )
                cause = component_fallback_error or primary_error
                _emit_mesh_build_failed(exc)
                if cause is not exc:
                    raise exc from cause
                raise
            _emit_mesh_build_failed(exc)
            raise

    latest_mesh_phase = "postprocessing"
    try:
        _check_linear_geometry(mesh, geometry_order)
        emit_progress_event(
            {
                "kind": "mesh_build_phase",
                "phase": latest_mesh_phase,
                "message": "Classifying the shared-domain mesh and finalizing region markers",
            }
        )
        if (
            build_mode not in {
                "conformal_occ",
                "conformal_occ_multi_object_mixed",
                "single_geometry_geo_ring",
                "single_geometry_geo_layered_box",
                "pure_prism_extruded_shared_domain",
            }
            and getattr(mesh, "mixed_layer_topology_certificate", None) is None
            and getattr(mesh, "pure_prism_topology_certificate", None) is None
        ):
            mesh = _drop_degenerate_tetrahedra(
                mesh,
                context=f"{build_mode} shared-domain mesh",
                fallbacks_triggered=fallbacks_triggered,
            )

        # Classify elements back to geometries
        source_markers = np.asarray(mesh.element_markers, dtype=np.uint32)
        assigned_markers = np.zeros(mesh.n_elements, dtype=np.uint32)
        region_markers: list[dict[str, object]] = []
        object_region_markers: list[dict[str, object]] = []
        if mixed_v2_direct:
            assert mixed_v2_components is not None
            box, ring_geometry, _outer, _inner, _offset = mixed_v2_components
            if not np.all(np.isin(source_markers, np.asarray([0, 1, 2], dtype=np.int32))):
                raise ValueError(
                    "mixed_v2_marker_coverage_invalid: expected air=0 and body markers 1/2"
                )
            assigned_markers = np.asarray(source_markers, dtype=np.uint32).copy()
            region_markers = [
                {"geometry_name": box.geometry_name, "marker": 1},
                {"geometry_name": ring_geometry.geometry_name, "marker": 2},
            ]
        elif coaxial_swept_v3_direct:
            assert coaxial_stack is not None
            _specs, _center_xy, coaxial_marker_pairs = coaxial_stack
            expected_markers = {0, *(marker for _name, marker in coaxial_marker_pairs)}
            if not all(int(m) in expected_markers for m in np.unique(source_markers).tolist()):
                raise ValueError(
                    f"coaxial_v3_marker_coverage_invalid: expected markers {sorted(expected_markers)}"
                )
            assigned_markers = np.asarray(source_markers, dtype=np.uint32).copy()
            region_markers = [
                {"geometry_name": name, "marker": marker}
                for name, marker in coaxial_marker_pairs
            ]
        elif result is not None:
            for used_marker, geometry in enumerate(geometries, start=1):
                source_marker = result.component_marker_tags.get(geometry.geometry_name)
                if source_marker is None:
                    raise ValueError(
                        f"component-aware shared FEM domain mesh is missing a marker for geometry "
                        f"'{geometry.geometry_name}'"
                    )
                assigned_markers[source_markers == source_marker] = used_marker
                region_markers.append(
                    {"geometry_name": geometry.geometry_name, "marker": used_marker}
                )
            next_marker = len(geometries) + 1
            for region in conformal_object_regions:
                region_id = str(region.get("region_id", "")).strip()
                source_marker = result.object_region_marker_tags.get(region_id)
                if source_marker is None:
                    raise ValueError(
                        f"conformal shared FEM domain mesh is missing marker for "
                        f"object region '{region_id}'"
                    )
                assigned_markers[source_markers == source_marker] = next_marker
                object_region_markers.append(
                    {"geometry_name": region_id, "marker": next_marker}
                )
                next_marker += 1
        else:
            marker_mapping = _match_geometry_bounds_to_source_markers(geometries, mesh)
            if marker_mapping is not None:
                for used_marker, geometry in enumerate(geometries, start=1):
                    source_marker = marker_mapping.get(geometry.geometry_name)
                    if source_marker is None:
                        raise ValueError(
                            f"shared FEM domain mesh classification could not map geometry "
                            f"'{geometry.geometry_name}' to a source marker"
                        )
                    assigned_markers[source_markers == source_marker] = used_marker
                    region_markers.append(
                        {"geometry_name": geometry.geometry_name, "marker": used_marker}
                    )
            else:
                element_centroids = np.asarray(
                    [
                        mesh.nodes[mesh.cell_node_ids(index)].mean(axis=0)
                        for index in range(mesh.n_elements)
                    ],
                    dtype=np.float64,
                )
                used_marker = 1
                for geometry in geometries:
                    inside = _contains_points_in_geometry(geometry, element_centroids)
                    overlap = inside & (assigned_markers != 0)
                    if np.any(overlap):
                        raise ValueError(
                            f"shared FEM domain mesh classification overlapped for '{geometry.geometry_name}'"
                        )
                    assigned_markers[inside] = used_marker
                    region_markers.append(
                        {"geometry_name": geometry.geometry_name, "marker": used_marker}
                    )
                    used_marker += 1

        if result is None and np.any(assigned_markers == 0):
            magnetic_source_mask = source_markers == 1
            if np.any(magnetic_source_mask & (assigned_markers == 0)):
                raise ValueError(
                    "shared FEM domain mesh contains magnetic elements that could not be mapped "
                    "back to any geometry"
                )

        tet4_only = bool(np.all(mesh.cell_types == "tet4"))
        markers_unchanged = np.array_equal(assigned_markers, mesh.element_markers)
        if tet4_only:
            final_per_domain_quality = build_per_domain_quality_from_mesh_arrays(
                mesh.nodes,
                mesh.elements,
                assigned_markers,
                mesh.quality,
            ) or mesh.per_domain_quality
        elif markers_unchanged:
            final_per_domain_quality = mesh.per_domain_quality
        else:
            final_per_domain_quality = _quality_reports_for_final_mixed_markers(
                mesh,
                assigned_markers,
            )
        if markers_unchanged and not tet4_only:
            # The canonical mixed shared-domain route already carries the
            # complete certificate on this exact MeshData.  Classification
            # only re-discovers the existing 0/1 partition, so constructing a
            # second object would repeat native certification and CSR setup.
            classified_mesh = mesh
        else:
            classified_mesh = MeshData(
                nodes=mesh.nodes,
                quadratic_geometry=mesh.quadratic_geometry,
                occ_build=mesh.occ_build,
                vertex_identity=mesh.vertex_identity,
                cell_types=mesh.cell_types,
                cell_offsets=mesh.cell_offsets,
                cell_nodes=mesh.cell_nodes,
                element_markers=assigned_markers,
                facet_types=mesh.facet_types,
                facet_roles=mesh.facet_roles,
                facet_offsets=mesh.facet_offsets,
                facet_nodes=mesh.facet_nodes,
                boundary_markers=mesh.boundary_markers,
                cell_global_ordinals=mesh.cell_global_ordinals,
                facet_global_ordinals=mesh.facet_global_ordinals,
                cell_mesh_parts=mesh.cell_mesh_parts,
                periodic_boundary_pairs=mesh.periodic_boundary_pairs,
                periodic_node_pairs=mesh.periodic_node_pairs,
                periodic_mesh_certificate=mesh.periodic_mesh_certificate,
                quality=mesh.quality,
                per_domain_quality=final_per_domain_quality,
                realization_report=mesh.realization_report,
                mixed_layer_topology_certificate=(
                    mesh.mixed_layer_topology_certificate
                    if markers_unchanged
                    else None
                ),
                pure_prism_topology_certificate=(
                    mesh.pure_prism_topology_certificate
                    if markers_unchanged
                    else None
                ),
            )
        requested_airbox_hmax, requested_hmax_by_geometry = _resolve_requested_partition_hmaxs(
            geometries, hints, airbox=airbox, mesh_workflow=mesh_workflow,
            per_object_recipes=per_object_recipes,
        )
        _emit_shared_domain_mesh_summary(
            classified_mesh, region_markers,
            requested_airbox_hmax=requested_airbox_hmax,
            requested_hmax_by_geometry=requested_hmax_by_geometry,
        )
        magnetic_submesh_signatures = _magnetic_submesh_signatures(
            classified_mesh,
            region_markers,
        )
        resolutions = result.selector_resolution if result is not None else []
        if rod_provenance:
            fragments = [row for row in resolutions if row.get("kind") == "woodpile_fragment"]
            if {row["geometry_name"] for row in fragments} != rod_provenance:
                raise ValueError("woodpile fragment provenance is missing from the OCC build")
            for row in fragments:
                name = str(row["geometry_name"])
                row["owner_object_id"] = (geometry_object_ids or {}).get(name, name)
                start, count = int(row["global_ordinal_start"]), int(row["cell_count"])
                markers = assigned_markers[start:start + count]
                if len(markers) != count or not count or not markers[0] or np.any(markers != markers[0]):
                    raise ValueError(f"woodpile '{name}' lost its fragment marker during classification")
                row["marker"] = int(markers[0])
        report = _build_shared_domain_build_report(
            geometries,
            hints,
            airbox=airbox,
            mesh_workflow=mesh_workflow,
            per_object_recipes=per_object_recipes,
            size_fields=list(mesh_options.size_fields),
            lower_bound_fields=list(mesh_options.lower_bound_fields),
            region_markers=region_markers,
            build_mode=build_mode,
            fallbacks_triggered=fallbacks_triggered,
            mesh_options=mesh_options,
            realized_mesh=classified_mesh,
            geometry_object_ids=geometry_object_ids,
            object_regions=object_regions,
            object_region_markers=object_region_markers,
            selector_resolution=resolutions,
            boundary_layer_result=result.boundary_layer_result if result is not None else None,
            orphan_entities=result.orphan_entities if result is not None else [],
            algorithm_3d_requested=(
                result.algorithm_3d_requested if result is not None else None
            ),
            algorithm_3d_effective=(
                result.algorithm_3d_effective if result is not None else None
            ),
            algorithm_3d_fallback_reason=(
                result.algorithm_3d_fallback_reason if result is not None else None
            ),
            magnetic_submesh_signatures=magnetic_submesh_signatures,
        )
        if stl_measurements:
            report = _dc_replace(
                report, operation_statuses=[*report.operation_statuses, *stl_measurements],
            )
        if swept_inherited_defaults_adapted:
            report = _dc_replace(
                report,
                operation_statuses=[
                    *report.operation_statuses,
                    MeshOperationStatus(
                        kind="swept_inherited_defaults_adapted",
                        scope="global",
                        requested=True,
                        status="applied",
                        reason="inherited tetrahedral optimizer/hmin skipped for swept topology",
                    ),
                ],
            )
        if classified_mesh.mixed_layer_topology_certificate is not None:
            certificate_payload = classified_mesh.mixed_layer_topology_certificate.to_dict()
            schema_version = certificate_payload.get("schema_version")
            is_v2 = schema_version == "mixed_layer_topology_certificate.v2"
            is_v3 = schema_version == "mixed_layer_topology_certificate.v3"
            report = _dc_replace(
                report,
                mixed_layer_topology_certificate=(
                    None if (is_v2 or is_v3) else certificate_payload
                ),
                mixed_layer_topology_certificate_v2=(
                    certificate_payload if is_v2 else None
                ),
                mixed_layer_topology_certificate_v3=(
                    certificate_payload if is_v3 else None
                ),
            )
        if classified_mesh.pure_prism_topology_certificate is not None:
            report = _dc_replace(
                report,
                pure_prism_topology_certificate=dict(
                    classified_mesh.pure_prism_topology_certificate
                ),
                degraded=False,
            )
        if classified_mesh.n_elements > 0:
            unique_families, family_counts = np.unique(
                classified_mesh.cell_types, return_counts=True
            )
            element_counts_by_type = {
                str(family): int(count)
                for family, count in zip(unique_families, family_counts, strict=True)
            }
            if set(element_counts_by_type.keys()) != {"tet4"}:
                report = _dc_replace(
                    report,
                    element_counts_by_type=element_counts_by_type,
                )
        if object_regions is not None:
            report = _dc_replace(
                report,
                object_region_markers=object_region_markers,
                authored_regions_count=max(
                    report.authored_regions_count,
                    len(object_regions),
                ),
                realized_regions_count=max(
                    report.realized_regions_count,
                    len(object_region_markers),
                ),
            )
        emit_progress_event(
            {
                "kind": "mesh_build_summary",
                "shared_domain_build_mode": report.build_mode,
                "n_nodes": classified_mesh.n_nodes,
                "n_elements": classified_mesh.n_elements,
                "n_boundary_faces": classified_mesh.n_boundary_faces,
                "mesh_statistics": classified_mesh.statistics_ir("shared_domain"),
                **{k: v for k, v in report.to_dict().items() if k != "build_mode"},
                "message": "Shared-domain mesh build finished",
            }
        )
        return classified_mesh, region_markers, report
    except Exception as exc:
        _emit_mesh_build_failed(exc)
        raise


def realize_fem_domain_mesh_asset_from_components(
    geometries: list[Geometry],
    hints: FEM,
    *,
    geometry_order: _GeometryOrderInput = _GeometryOrderDefault.FROM_HINTS,
    study_universe: Mapping[str, object] | None = None,
    mesh_workflow: Mapping[str, object] | None = None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None = None,
    assembly_policy: SharedMeshAssemblyPolicy | None = None,
    object_regions: list[dict[str, object]] | None = None,
    body_material_fields: Mapping[str, Mapping[str, object]] | None = None,
    geometry_object_ids: Mapping[str, str] | None = None,
    auxiliary_geometry_roles: Mapping[str, str] | None = None,
    spacer_kinds_by_pair: Mapping[tuple[str, str], str] | None = None,
    vcma_interface_hints: Sequence[Mapping[str, object]] | None = None,
) -> tuple[MeshData, list[dict[str, object]]]:
    """Build a shared mesh using the geometry order contract of :func:`realize_fem_mesh_asset`."""
    mesh, region_markers, _report = _realize_fem_domain_mesh_asset_from_components_impl(
        geometries,
        hints,
        study_universe=study_universe,
        geometry_order=geometry_order,
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
        assembly_policy=assembly_policy,
        object_regions=object_regions,
        body_material_fields=body_material_fields,
        geometry_object_ids=geometry_object_ids,
        auxiliary_geometry_roles=auxiliary_geometry_roles,
        spacer_kinds_by_pair=spacer_kinds_by_pair,
        vcma_interface_hints=vcma_interface_hints,
    )
    return mesh, region_markers


def realize_fem_domain_mesh_asset_from_components_with_report(
    geometries: list[Geometry],
    hints: FEM,
    *,
    geometry_order: _GeometryOrderInput = _GeometryOrderDefault.FROM_HINTS,
    study_universe: Mapping[str, object] | None = None,
    mesh_workflow: Mapping[str, object] | None = None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None = None,
    assembly_policy: SharedMeshAssemblyPolicy | None = None,
    object_regions: list[dict[str, object]] | None = None,
    body_material_fields: Mapping[str, Mapping[str, object]] | None = None,
    geometry_object_ids: Mapping[str, str] | None = None,
    auxiliary_geometry_roles: Mapping[str, str] | None = None,
    spacer_kinds_by_pair: Mapping[tuple[str, str], str] | None = None,
    vcma_interface_hints: Sequence[Mapping[str, object]] | None = None,
) -> tuple[MeshData, list[dict[str, object]], SharedDomainBuildReport]:
    return _realize_fem_domain_mesh_asset_from_components_impl(
        geometries,
        hints,
        study_universe=study_universe,
        geometry_order=geometry_order,
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
        assembly_policy=assembly_policy,
        object_regions=object_regions,
        body_material_fields=body_material_fields,
        geometry_object_ids=geometry_object_ids,
        auxiliary_geometry_roles=auxiliary_geometry_roles,
        spacer_kinds_by_pair=spacer_kinds_by_pair,
        vcma_interface_hints=vcma_interface_hints,
    )


def realize_fdm_grid_asset(
    geometry: Geometry,
    hints: FDM,
    *,
    study_universe: Mapping[str, object] | None = None,
) -> VoxelMaskData:
    """Resolve an FDM grid asset by voxelizing the shared geometry contract."""

    base_geometry, translation = _split_outer_translation(geometry)
    tight = voxelize_geometry(base_geometry, hints.cell)
    return _apply_study_universe_to_fdm_asset(
        tight,
        translation=translation,
        study_universe=study_universe,
    )
