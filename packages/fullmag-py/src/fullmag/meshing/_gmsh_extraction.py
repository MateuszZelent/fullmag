from __future__ import annotations

from dataclasses import replace
import hashlib
from pathlib import Path
from typing import Any

import numpy as np
from numpy.typing import NDArray

from fullmag._progress import emit_progress

from ._gmsh_types import (
    GAMMA_MIN_QUALITY_THRESHOLD,
    SICN_P05_QUALITY_THRESHOLD,
    SUPPORTED_BOUNDARY_ELEMENTS,
    SUPPORTED_VOLUME_ELEMENTS,
    MeshData,
    _canonical_marker_array,
    MeshOptions,
    MeshQualityReport,
)
from ._gmsh_infra import _import_meshio


class UnsupportedGmshElementError(ValueError):
    """Raised when a Gmsh element cannot be represented by :class:`MeshData`."""

    def __init__(
        self,
        *,
        element_type: int | str,
        name: str,
        dimension: int,
        order: int,
        arity: int,
        primary_arity: int,
        context: str,
    ) -> None:
        self.element_type = element_type
        self.element_name = name
        self.dimension = int(dimension)
        self.order = int(order)
        self.arity = int(arity)
        self.primary_arity = int(primary_arity)
        self.context = context
        self.rejected_element_types = [
            {
                "element_type": element_type,
                "name": name,
                "dimension": self.dimension,
                "order": self.order,
                "arity": self.arity,
                "primary_arity": self.primary_arity,
                "context": context,
            }
        ]
        super().__init__(
            f"unsupported Gmsh element type {element_type} ({name}) in {context}: "
            f"dimension={self.dimension}, order={self.order}, arity={self.arity}, "
            f"primary_arity={self.primary_arity}"
        )


class MeshPhysicalTagCoverageError(ValueError):
    """Raised when volume elements cannot be mapped to physical groups."""

    def __init__(
        self,
        *,
        all_tags: list[int],
        missing_tags: list[int] | tuple[int, ...] = (),
        extra_tags: list[int] | tuple[int, ...] = (),
        duplicate_tags: dict[int, tuple[int, ...]] | None = None,
    ) -> None:
        self.code = "physical_tag_coverage_error"
        self.pointer = "/physical_groups/volume"
        self.all_tags = tuple(int(tag) for tag in all_tags)
        self.missing_tags = tuple(int(tag) for tag in missing_tags)
        self.extra_tags = tuple(int(tag) for tag in extra_tags)
        self.duplicate_tags = {
            int(tag): tuple(int(marker) for marker in markers)
            for tag, markers in (duplicate_tags or {}).items()
        }
        reasons: list[str] = []
        if self.missing_tags:
            reasons.append(f"missing element tags={list(self.missing_tags[:8])}")
        if self.extra_tags:
            reasons.append(f"unrequested element tags={list(self.extra_tags[:8])}")
        if self.duplicate_tags:
            reasons.append(
                "duplicate mappings="
                + str({tag: list(markers) for tag, markers in list(self.duplicate_tags.items())[:8]})
            )
        detail = "; ".join(reasons) if reasons else "incomplete physical-group mapping"
        super().__init__(
            f"{self.code} at {self.pointer}: every volume element must have exactly "
            f"one physical-group marker; {detail}"
        )

    def to_dict(self) -> dict[str, object]:
        """Return a stable structured extraction failure for API/CI callers."""

        return {
            "schema_version": "mesh_quality_failure.v2",
            "code": self.code,
            "pointer": self.pointer,
            "metric_id": "physical_group_marker.v1",
            "threshold": None,
            "observed": None,
            "comparator": "must_cover_all_volume_elements",
            "family": None,
            "material_region": None,
            "zone": None,
            "element_ordinals": [],
            "policy_fingerprint": None,
            "topology_fingerprint": None,
            "evidence_path": None,
            "details": {
                "all_tags": list(self.all_tags),
                "missing_tags": list(self.missing_tags),
                "extra_tags": list(self.extra_tags),
                "duplicate_tags": {
                    str(tag): list(markers)
                    for tag, markers in self.duplicate_tags.items()
                },
            },
        }


class GmshQualityExtractionError(ValueError):
    """Raised when Gmsh returns malformed quality data."""

    def __init__(
        self,
        *,
        channel: str,
        expected_count: int,
        actual_count: int | None = None,
        nonfinite_indices: tuple[int, ...] = (),
        reason: str | None = None,
    ) -> None:
        self.code = "gmsh_quality_malformed"
        self.channel = str(channel)
        self.pointer = f"/quality/{self.channel}"
        self.expected_count = int(expected_count)
        self.actual_count = None if actual_count is None else int(actual_count)
        self.nonfinite_indices = tuple(int(index) for index in nonfinite_indices)
        if reason is None:
            if actual_count is not None and actual_count != expected_count:
                reason = f"expected {expected_count} values, got {actual_count}"
            else:
                reason = f"non-finite values at indices {list(self.nonfinite_indices[:8])}"
        super().__init__(f"{self.code} at {self.pointer}: {reason}")

    def to_dict(self) -> dict[str, object]:
        """Return a stable structured extraction failure for API/CI callers."""

        return {
            "schema_version": "mesh_quality_failure.v2",
            "code": self.code,
            "pointer": self.pointer,
            "metric_id": self.channel,
            "threshold": self.expected_count,
            "observed": self.actual_count,
            "comparator": "count_and_finite",
            "family": None,
            "material_region": None,
            "zone": None,
            "element_ordinals": list(self.nonfinite_indices),
            "policy_fingerprint": None,
            "topology_fingerprint": None,
            "evidence_path": None,
            "details": {
                "expected_count": self.expected_count,
                "actual_count": self.actual_count,
                "nonfinite_indices": list(self.nonfinite_indices),
            },
        }


def _gmsh_element_properties(
    gmsh: Any,
    element_type: int,
    *,
    dimension: int,
    supported: dict[int, tuple[str, int]],
    context: str,
) -> tuple[int, str]:
    """Resolve one exact supported Gmsh element type before reading connectivity."""
    name, element_dimension, order, arity, _parametric, primary_arity = (
        gmsh.model.mesh.getElementProperties(int(element_type))
    )
    expected = supported.get(int(element_type))
    if (
        expected is None
        or int(element_dimension) != int(dimension)
        or int(arity) != int(expected[1])
        or int(primary_arity) != int(expected[1])
    ):
        raise UnsupportedGmshElementError(
            element_type=int(element_type),
            name=str(name),
            dimension=int(element_dimension),
            order=int(order),
            arity=int(arity),
            primary_arity=int(primary_arity),
            context=context,
        )
    return int(arity), str(expected[0])


def _validate_gmsh_element_blocks(gmsh: Any, *, dimension: int) -> None:
    """Validate all elements in one dimension before selecting physical groups."""
    supported = SUPPORTED_VOLUME_ELEMENTS if dimension == 3 else SUPPORTED_BOUNDARY_ELEMENTS
    element_types, _tags, _node_tags = gmsh.model.mesh.getElements(dim=dimension)
    for element_type in element_types:
        _gmsh_element_properties(
            gmsh,
            int(element_type),
            dimension=dimension,
            supported=supported,
            context=("volume extraction" if dimension == 3 else "boundary extraction"),
        )


def _cell_blocks(mesh: Any, allowed: set[str], allow_empty: bool = False) -> NDArray[np.int32]:
    blocks = [
        np.asarray(cell_block.data, dtype=np.int32)
        for cell_block in mesh.cells
        if cell_block.type in allowed
    ]
    if blocks:
        return np.concatenate(blocks, axis=0)
    if allow_empty:
        width = 3 if "triangle" in allowed else 4
        return np.zeros((0, width), dtype=np.int32)
    raise ValueError(f"mesh does not contain required cell types: {sorted(allowed)}")


def _first_cell_block(mesh: Any, allowed: set[str], allow_empty: bool = False) -> NDArray[np.int32]:
    blocks = _cell_blocks(mesh, allowed, allow_empty=allow_empty)
    if blocks.shape[0] == 0:
        return blocks
    for cell_block in mesh.cells:
        if cell_block.type in allowed:
            return np.asarray(cell_block.data, dtype=np.int32)
    return blocks


def _semantic_marker_from_name(name: str | None, marker: int) -> int:
    normalized = (name or "").strip().lower().replace("-", "_").replace(" ", "_")
    if normalized in {"air", "airbox", "air_box", "__air__"}:
        return 0
    return int(marker)


def _meshio_physical_name_map(mesh: Any, *, dim: int | None = None) -> dict[int, str]:
    field_data = getattr(mesh, "field_data", {}) or {}
    result: dict[int, str] = {}
    for name, raw in field_data.items():
        values = np.asarray(raw).reshape(-1)
        if values.size == 0:
            continue
        marker = int(values[0])
        field_dim = int(values[1]) if values.size > 1 else None
        if dim is None or field_dim is None or field_dim == dim:
            result[marker] = str(name)
    return result


def _meshio_cell_markers(mesh: Any, *, cell_type: str, fallback: int = 1, preserve_physical_tags: bool = False) -> NDArray[np.uint32]:
    cell_blocks = list(getattr(mesh, "cells", []))
    matching_indices = [
        index for index, cell_block in enumerate(cell_blocks)
        if getattr(cell_block, "type", None) == cell_type
    ]
    if not matching_indices:
        return np.ones((0,), dtype=np.uint32)

    total = sum(int(np.asarray(cell_blocks[index].data).shape[0]) for index in matching_indices)
    markers = np.full(total, int(_canonical_marker_array([fallback], "fallback marker")[0]), dtype=np.uint32)

    def apply_block_values(values_by_block: list[Any], name_map: dict[int, str]) -> bool:
        offset = 0
        applied = False
        for block_index in matching_indices:
            count = int(np.asarray(cell_blocks[block_index].data).shape[0])
            if block_index < len(values_by_block):
                values = _canonical_marker_array(np.asarray(values_by_block[block_index]).reshape(-1), "meshio physical markers")
                if values.shape[0] == count:
                    for local_index, marker in enumerate(values):
                        markers[offset + local_index] = _semantic_marker_from_name(
                            None if preserve_physical_tags else name_map.get(int(marker)),
                            int(marker),
                        )
                    applied = True
            offset += count
        return applied

    dim = 2 if cell_type == "triangle" else 3
    name_map = _meshio_physical_name_map(mesh, dim=dim)
    cell_data = getattr(mesh, "cell_data", {}) or {}
    for key in ("gmsh:physical", "medit:ref"):
        values_by_block = cell_data.get(key)
        if values_by_block is not None and apply_block_values(list(values_by_block), name_map):
            return markers

    cell_sets = getattr(mesh, "cell_sets", {}) or {}
    if cell_sets:
        offset_by_block: dict[int, int] = {}
        offset = 0
        for block_index in matching_indices:
            offset_by_block[block_index] = offset
            offset += int(np.asarray(cell_blocks[block_index].data).shape[0])
        next_marker = 1
        applied = False
        for set_name in sorted(cell_sets):
            semantic_marker = _semantic_marker_from_name(None if preserve_physical_tags else str(set_name), next_marker)
            if semantic_marker != 0:
                next_marker += 1
            for block_index, indices in enumerate(cell_sets[set_name]):
                if block_index not in offset_by_block:
                    continue
                block_count = int(np.asarray(cell_blocks[block_index].data).shape[0])
                for local_index in np.asarray(indices, dtype=np.int64).reshape(-1):
                    if 0 <= int(local_index) < block_count:
                        markers[offset_by_block[block_index] + int(local_index)] = semantic_marker
                        applied = True
        if applied:
            return markers

    return markers


def _read_mesh_file(path: Path, *, preserve_physical_tags: bool = False) -> MeshData:
    meshio = _import_meshio()
    mesh = meshio.read(path)
    _reject_unsupported_meshio_elements(mesh)
    nodes = np.asarray(mesh.points[:, :3], dtype=np.float64)
    cell_types, cell_offsets, cell_nodes, element_markers = _meshio_typed_topology(
        mesh,
        _MESHIO_VOLUME_TYPES, preserve_physical_tags=preserve_physical_tags,
    )
    facet_types, facet_offsets, facet_nodes, boundary_markers = _meshio_typed_topology(
        mesh,
        _MESHIO_FACET_TYPES, preserve_physical_tags=preserve_physical_tags,
    )
    facet_roles = _derive_facet_roles(
        cell_types,
        cell_offsets,
        cell_nodes,
        element_markers,
        facet_offsets,
        facet_nodes,
        boundary_markers,
    )
    mesh = MeshData(
        nodes=nodes,
        cell_types=cell_types,
        cell_offsets=cell_offsets,
        cell_nodes=cell_nodes,
        element_markers=element_markers,
        facet_types=facet_types,
        facet_roles=facet_roles,
        facet_offsets=facet_offsets,
        facet_nodes=facet_nodes,
        boundary_markers=boundary_markers,
        cell_global_ordinals=np.arange(len(cell_types), dtype=np.int64),
        facet_global_ordinals=np.arange(len(facet_types), dtype=np.int64),
    )
    return mesh


_MESHIO_SUPPORTED_ELEMENTS: dict[str, tuple[int, int, int]] = {
    "tetra": (3, 1, 4),
    "wedge": (3, 1, 6),
    "prism": (3, 1, 6),
    "pyramid": (3, 1, 5),
    "hexahedron": (3, 1, 8),
    "triangle": (2, 1, 3),
    "quad": (2, 1, 4),
}

# Gmsh linear element IDs are an ingress detail. Keep the conversion to the
# canonical Fullmag local-node order explicit even where the current mapping
# is identity, so a future family cannot accidentally inherit prefix/order
# assumptions. Gmsh 4.15 Prism 6 uses bottom (0,1,2), top (3,4,5), matching
# Fullmag's positive-reference ``prism6`` convention.
_GMSH_TO_FULLMAG_NODE_PERMUTATION: dict[int, tuple[int, ...]] = {
    2: (0, 1, 2),
    3: (0, 1, 2, 3),
    4: (0, 1, 2, 3),
    5: (0, 1, 2, 3, 4, 5, 6, 7),
    6: (0, 1, 2, 3, 4, 5),
    7: (0, 1, 2, 3, 4),
}


def _canonical_gmsh_nodes(element_type: int, nodes: list[int]) -> list[int]:
    try:
        permutation = _GMSH_TO_FULLMAG_NODE_PERMUTATION[int(element_type)]
    except KeyError as exc:
        raise ValueError(
            f"missing canonical Fullmag node permutation for Gmsh element type {element_type}"
        ) from exc
    if len(nodes) != len(permutation):
        raise ValueError(
            f"Gmsh element type {element_type} has {len(nodes)} nodes; "
            f"canonical permutation expects {len(permutation)}"
        )
    return [nodes[index] for index in permutation]


def _canonical_gmsh_connectivity(
    element_type: int,
    node_tags: Any,
    node_index: dict[int, int],
    node_lookup: NDArray[np.int32] | None,
) -> NDArray[np.int32]:
    """Remap one Gmsh connectivity block without iterating element-by-element.

    Large shared-domain meshes can contain millions of volume elements.  The
    previous extraction path converted every element through Python lists,
    which made materialization quadratic in allocation overhead and consumed
    several gigabytes before the FEM runtime could start.  Keep the same
    explicit local-node permutation while remapping the whole block in NumPy.
    """
    permutation = _GMSH_TO_FULLMAG_NODE_PERMUTATION.get(int(element_type))
    if permutation is None:
        raise ValueError(
            f"missing canonical Fullmag node permutation for Gmsh element type {element_type}"
        )
    raw = np.asarray(node_tags, dtype=np.int64).reshape(-1)
    arity = len(permutation)
    if raw.size % arity:
        raise ValueError(
            f"Gmsh element type {element_type} connectivity has {raw.size} nodes; "
            f"expected a multiple of {arity}"
        )
    if node_lookup is not None:
        mapped = node_lookup[raw]
        if np.any(mapped < 0):
            raise ValueError(f"Gmsh connectivity references an unknown node tag for element type {element_type}")
    else:
        mapped = np.fromiter(
            (node_index[int(tag)] for tag in raw),
            dtype=np.int32,
            count=raw.size,
        )
    return mapped.reshape(-1, arity)[:, permutation]


def _build_node_lookup(node_tags: NDArray[Any]) -> tuple[dict[int, int], NDArray[np.int32] | None]:
    """Build a compact array lookup when Gmsh tags are close to contiguous."""
    tags = np.asarray(node_tags, dtype=np.int64).reshape(-1)
    node_index = {int(tag): index for index, tag in enumerate(tags)}
    if tags.size == 0:
        return node_index, None
    max_tag = int(tags.max())
    # Gmsh normally emits dense positive tags.  Avoid allocating a huge table
    # for imported meshes whose tags are sparse or externally assigned.
    if max_tag > max(1024, tags.size * 4):
        return node_index, None
    lookup = np.full(max_tag + 1, -1, dtype=np.int32)
    lookup[tags] = np.arange(tags.size, dtype=np.int32)
    return node_index, lookup
_MESHIO_VOLUME_TYPES = {
    "tetra": "tet4",
    "wedge": "prism6",
    "prism": "prism6",
    "pyramid": "pyramid5",
    "hexahedron": "hex8",
}

_CELL_LOCAL_FACETS: dict[str, tuple[tuple[int, ...], ...]] = {
    "tet4": ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3)),
    "prism6": ((0, 1, 2), (3, 5, 4), (0, 3, 4, 1), (1, 4, 5, 2), (2, 5, 3, 0)),
    "pyramid5": ((0, 3, 2, 1), (0, 1, 4), (1, 2, 4), (2, 3, 4), (3, 0, 4)),
    "hex8": ((0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7)),
}


def _drop_unattached_provisional_facets(
    cell_types: object,
    cell_offsets: object,
    cell_nodes: object,
    facet_types: list[str],
    facet_offsets: NDArray[np.int64],
    facet_nodes: NDArray[np.int32],
    boundary_markers: NDArray[np.uint32],
    provisional_interface_markers: set[int],
) -> tuple[list[str], NDArray[np.int64], NDArray[np.int32], NDArray[np.uint32]]:
    """Drop only declared provisional facets absent from volume topology.

    Gmsh can retain triangles from the embedded STL constraint which are not
    faces of any generated tetrahedron.  They are useful during generation but
    are not valid ``MeshData`` facets and are recreated from the frozen mesh
    after the air cells are clipped.
    """
    types = np.asarray(cell_types, dtype=np.str_)
    offsets = np.asarray(cell_offsets, dtype=np.int64)
    nodes = np.asarray(cell_nodes, dtype=np.int32)
    volume_facets: set[tuple[int, ...]] = set()
    for ordinal, cell_type in enumerate(types.tolist()):
        item = nodes[offsets[ordinal] : offsets[ordinal + 1]]
        for local_facet in _CELL_LOCAL_FACETS[cell_type]:
            volume_facets.add(
                tuple(sorted(int(item[index]) for index in local_facet))
            )

    kept_types: list[str] = []
    kept_offsets = [0]
    kept_nodes: list[int] = []
    kept_markers: list[int] = []
    for ordinal, facet_type in enumerate(facet_types):
        item = facet_nodes[facet_offsets[ordinal] : facet_offsets[ordinal + 1]]
        marker = int(boundary_markers[ordinal])
        key = tuple(sorted(int(node) for node in item))
        if marker in provisional_interface_markers and key not in volume_facets:
            continue
        kept_types.append(facet_type)
        kept_nodes.extend(int(node) for node in item)
        kept_offsets.append(len(kept_nodes))
        kept_markers.append(marker)
    return (
        kept_types,
        np.asarray(kept_offsets, dtype=np.int64),
        np.asarray(kept_nodes, dtype=np.int32),
        np.asarray(kept_markers, dtype=np.uint32),
    )


def _is_tet4_provisional_interface_topology(
    cell_types: object,
) -> bool:
    types = np.asarray(cell_types, dtype=np.str_)
    return bool(len(types) > 0 and np.all(types == "tet4"))


def _derive_facet_roles_reference(
    cell_types: object,
    cell_offsets: object,
    cell_nodes: object,
    element_markers: object,
    facet_offsets: object,
    facet_nodes: object,
    boundary_markers: object,
    *,
    periodic_markers: set[int] | None = None,
    provisional_interface_markers: set[int] | None = None,
) -> list[str]:
    types = np.asarray(cell_types, dtype=np.str_)
    offsets = np.asarray(cell_offsets, dtype=np.int64)
    nodes = np.asarray(cell_nodes, dtype=np.int32)
    markers = np.asarray(element_markers, dtype=np.uint32)
    adjacency: dict[tuple[int, ...], list[int]] = {}
    for ordinal, cell_type in enumerate(types.tolist()):
        item = nodes[offsets[ordinal] : offsets[ordinal + 1]]
        for local_facet in _CELL_LOCAL_FACETS[cell_type]:
            key = tuple(sorted(int(item[index]) for index in local_facet))
            adjacency.setdefault(key, []).append(int(markers[ordinal]))

    face_offsets = np.asarray(facet_offsets, dtype=np.int64)
    face_nodes = np.asarray(facet_nodes, dtype=np.int32)
    face_markers = np.asarray(boundary_markers, dtype=np.uint32)
    seams = periodic_markers or set()
    provisional_interfaces = provisional_interface_markers or set()
    provisional_interface_allowed = _is_tet4_provisional_interface_topology(types)
    roles: list[str] = []
    for ordinal in range(len(face_offsets) - 1):
        if int(face_markers[ordinal]) in seams:
            roles.append("periodic_seam")
            continue
        key = tuple(sorted(int(node) for node in face_nodes[face_offsets[ordinal] : face_offsets[ordinal + 1]]))
        adjacent = adjacency.get(key, [])
        if len(adjacent) == 1:
            roles.append("exterior")
        elif len(adjacent) == 2 and adjacent[0] != adjacent[1]:
            roles.append("material_interface")
        elif (
            len(adjacent) == 2
            and int(face_markers[ordinal]) in provisional_interfaces
            and provisional_interface_allowed
        ):
            # Frozen-submesh air generation temporarily meshes both sides of
            # its embedded marker-10 surface as air.  The inside cells are
            # clipped immediately after extraction, making this the certified
            # magnetic-air interface.  Keep this exception explicit so an
            # arbitrary same-region internal facet still fails closed.
            roles.append("material_interface")
        else:
            raise ValueError(
                f"facet {ordinal} cannot derive a canonical role from volume adjacency {adjacent}"
            )
    return roles


class _FacetRoleVectorizationUnavailable(Exception):
    """Internal signal to retain the reference path for irregular meshes."""


def _face_key_view(faces: NDArray[np.int32]) -> np.ndarray:
    """Return sortable structured keys for fixed-arity face rows."""
    arity = int(faces.shape[1])
    dtype = np.dtype([(f"node_{index}", np.int32) for index in range(arity)])
    return np.ascontiguousarray(faces, dtype=np.int32).view(dtype).reshape(-1)


def _build_face_adjacency(
    cell_types: NDArray[np.str_],
    cell_offsets: NDArray[np.int64],
    cell_nodes: NDArray[np.int32],
    element_markers: NDArray[np.uint32],
) -> dict[int, tuple[np.ndarray, NDArray[np.int32], NDArray[np.uint32], NDArray[np.int64]]]:
    """Build fixed-arity volume-face adjacency tables in vectorized blocks."""
    face_blocks: dict[int, list[NDArray[np.int32]]] = {}
    marker_blocks: dict[int, list[NDArray[np.uint32]]] = {}
    for cell_type, local_facets in _CELL_LOCAL_FACETS.items():
        ordinals = np.flatnonzero(cell_types == cell_type)
        if ordinals.size == 0:
            continue
        widths = cell_offsets[ordinals + 1] - cell_offsets[ordinals]
        if np.any(widths != widths[0]):
            raise _FacetRoleVectorizationUnavailable(
                f"non-uniform {cell_type} cell widths cannot be vectorized"
            )
        cell_width = int(widths[0])
        starts = cell_offsets[ordinals]
        elements = cell_nodes[starts[:, None] + np.arange(cell_width, dtype=np.int64)]
        markers = element_markers[ordinals]
        for local_facet in local_facets:
            arity = len(local_facet)
            faces = np.sort(elements[:, local_facet], axis=1).astype(np.int32, copy=False)
            face_blocks.setdefault(arity, []).append(faces)
            marker_blocks.setdefault(arity, []).append(markers)

    adjacency: dict[int, tuple[np.ndarray, NDArray[np.int32], NDArray[np.uint32], NDArray[np.int64]]] = {}
    for arity, blocks in face_blocks.items():
        faces = np.concatenate(blocks, axis=0)
        markers = np.concatenate(marker_blocks[arity]).astype(np.uint32, copy=False)
        order = np.lexsort(faces[:, ::-1].T)
        sorted_faces = faces[order]
        sorted_markers = markers[order]
        first = np.empty(len(sorted_faces), dtype=bool)
        first[0] = True
        first[1:] = np.any(sorted_faces[1:] != sorted_faces[:-1], axis=1)
        group_starts = np.flatnonzero(first)
        group_ids = np.cumsum(first, dtype=np.int64) - 1
        group_counts = np.bincount(group_ids, minlength=len(group_starts)).astype(
            np.int32, copy=False
        )
        group_first_markers = sorted_markers[group_starts]
        group_second_markers = np.full(len(group_starts), -1, dtype=np.int64)
        row_positions = np.arange(len(sorted_faces), dtype=np.int64) - np.maximum.accumulate(
            np.where(first, np.arange(len(sorted_faces), dtype=np.int64), 0)
        )
        second_rows = np.flatnonzero(row_positions == 1)
        group_second_markers[group_ids[second_rows]] = sorted_markers[second_rows]
        adjacency[arity] = (
            _face_key_view(sorted_faces[group_starts]),
            group_counts,
            group_first_markers,
            group_second_markers,
        )
    return adjacency


def _derive_facet_roles(
    cell_types: object,
    cell_offsets: object,
    cell_nodes: object,
    element_markers: object,
    facet_offsets: object,
    facet_nodes: object,
    boundary_markers: object,
    *,
    periodic_markers: set[int] | None = None,
    provisional_interface_markers: set[int] | None = None,
    boundary_role_markers: tuple[int, int] | None = None,
) -> list[str]:
    """Derive canonical boundary roles from topology or qualified markers."""
    types = np.asarray(cell_types, dtype=np.str_)
    offsets = np.asarray(cell_offsets, dtype=np.int64)
    nodes = np.asarray(cell_nodes, dtype=np.int32)
    markers = np.asarray(element_markers, dtype=np.uint32)
    face_offsets = np.asarray(facet_offsets, dtype=np.int64)
    face_nodes = np.asarray(facet_nodes, dtype=np.int32)
    face_markers = np.asarray(boundary_markers, dtype=np.uint32)
    if len(face_offsets) <= 1:
        return []
    seams = periodic_markers or set()
    if boundary_role_markers is not None:
        interface_marker, exterior_marker = (
            int(boundary_role_markers[0]),
            int(boundary_role_markers[1]),
        )
        if interface_marker == exterior_marker:
            raise ValueError(
                "qualified boundary interface and exterior markers must be distinct"
            )
        seam_mask = np.isin(face_markers, tuple(seams))
        interface_mask = face_markers == interface_marker
        exterior_mask = face_markers == exterior_marker
        unknown = ~(seam_mask | interface_mask | exterior_mask)
        if np.any(unknown):
            failed = int(np.flatnonzero(unknown)[0])
            raise ValueError(
                "qualified boundary role extraction encountered unsupported "
                f"marker {int(face_markers[failed])} at facet {failed}"
            )
        roles = np.empty(len(face_markers), dtype=object)
        roles[seam_mask] = "periodic_seam"
        roles[interface_mask & ~seam_mask] = "material_interface"
        roles[exterior_mask & ~seam_mask] = "exterior"
        return roles.tolist()
    provisional_interfaces = provisional_interface_markers or set()
    provisional_interface_allowed = _is_tet4_provisional_interface_topology(types)
    face_arities = np.diff(face_offsets)
    n_facets = len(face_arities)
    roles = np.empty(n_facets, dtype=object)
    roles[:] = ""

    # Boundary faces are the only faces whose role is requested.  Keep their
    # sorted keys and match volume faces against them block-by-block; storing a
    # dictionary entry for every volume face is prohibitive for 500k+ node
    # shared-domain meshes.
    boundary_tables: dict[int, tuple[np.ndarray, NDArray[np.int64]]] = {}
    for arity in np.unique(face_arities):
        ordinal_indices = np.flatnonzero(face_arities == int(arity))
        starts = face_offsets[ordinal_indices]
        faces = np.sort(
            face_nodes[starts[:, None] + np.arange(int(arity), dtype=np.int64)], axis=1
        ).astype(np.int32, copy=False)
        keys = _face_key_view(faces)
        order = np.argsort(keys, kind="stable")
        boundary_tables[int(arity)] = (keys[order], ordinal_indices[order])

    owner_count = np.zeros(n_facets, dtype=np.int8)
    owner_first = np.full(n_facets, -1, dtype=np.int64)
    owner_second = np.full(n_facets, -1, dtype=np.int64)
    owner_overflow = np.zeros(n_facets, dtype=bool)

    for cell_type, local_facets in _CELL_LOCAL_FACETS.items():
        cell_ordinals = np.flatnonzero(types == cell_type)
        if cell_ordinals.size == 0:
            continue
        widths = offsets[cell_ordinals + 1] - offsets[cell_ordinals]
        if np.any(widths != widths[0]):
            return _derive_facet_roles_reference(
                cell_types,
                cell_offsets,
                cell_nodes,
                element_markers,
                facet_offsets,
                facet_nodes,
                boundary_markers,
                periodic_markers=periodic_markers,
                provisional_interface_markers=provisional_interface_markers,
            )
        starts = offsets[cell_ordinals]
        elements = nodes[starts[:, None] + np.arange(int(widths[0]), dtype=np.int64)]
        element_markers = markers[cell_ordinals]
        for local_facet in local_facets:
            arity = len(local_facet)
            table = boundary_tables.get(arity)
            if table is None:
                continue
            faces = np.sort(elements[:, local_facet], axis=1).astype(np.int32, copy=False)
            keys = _face_key_view(faces)
            table_keys, table_ordinals = table
            positions = np.searchsorted(table_keys, keys)
            valid = positions < len(table_keys)
            if np.any(valid):
                valid_positions = positions[valid]
                valid[valid] &= table_keys[valid_positions] == keys[valid]
            if not np.any(valid):
                continue
            matched_ordinals = table_ordinals[positions[valid]]
            matched_markers = element_markers[valid]
            order = np.argsort(matched_ordinals, kind="stable")
            sorted_ordinals = matched_ordinals[order]
            sorted_markers = matched_markers[order]
            first = np.empty(len(sorted_ordinals), dtype=bool)
            first[0] = True
            first[1:] = sorted_ordinals[1:] != sorted_ordinals[:-1]
            group_starts = np.flatnonzero(first)
            group_ids = np.cumsum(first, dtype=np.int64) - 1
            group_counts = np.bincount(
                group_ids, minlength=len(group_starts)
            ).astype(np.int8, copy=False)
            unique_ordinals = sorted_ordinals[group_starts]
            group_first_markers = sorted_markers[group_starts]
            group_second_markers = np.full(len(group_starts), -1, dtype=np.int64)
            row_positions = np.arange(len(sorted_ordinals), dtype=np.int64) - np.maximum.accumulate(
                np.where(first, np.arange(len(sorted_ordinals), dtype=np.int64), 0)
            )
            second_rows = np.flatnonzero(row_positions == 1)
            group_second_markers[group_ids[second_rows]] = sorted_markers[second_rows]

            previous_counts = owner_count[unique_ordinals]
            owner_overflow[unique_ordinals] |= (
                (group_counts > 2) | (previous_counts + group_counts > 2)
            )
            empty = previous_counts == 0
            owner_first[unique_ordinals[empty]] = group_first_markers[empty]
            owner_second[unique_ordinals[empty & (group_counts >= 2)]] = group_second_markers[
                empty & (group_counts >= 2)
            ]
            one_existing = previous_counts == 1
            owner_second[unique_ordinals[one_existing]] = group_first_markers[one_existing]
            owner_count[unique_ordinals] = np.minimum(2, previous_counts + group_counts)

    provisional_values = np.asarray(tuple(provisional_interfaces), dtype=np.uint32)
    for arity in np.unique(face_arities):
        ordinal_indices = np.flatnonzero(face_arities == int(arity))
        seam_mask = np.isin(face_markers[ordinal_indices], tuple(seams))
        roles[ordinal_indices[seam_mask]] = "periodic_seam"
        active_ordinals = ordinal_indices[~seam_mask]
        if active_ordinals.size == 0:
            continue
        counts = owner_count[active_ordinals]
        external = counts == 1
        interface = (counts == 2) & (
            owner_first[active_ordinals] != owner_second[active_ordinals]
        )
        if provisional_values.size and provisional_interface_allowed:
            interface |= (counts == 2) & np.isin(
                face_markers[active_ordinals], provisional_values
            )
        accepted = (external | interface) & ~owner_overflow[active_ordinals]
        roles[active_ordinals[external & accepted]] = "exterior"
        roles[active_ordinals[interface & accepted]] = "material_interface"
        invalid = ~accepted
        if np.any(invalid):
            failed_position = int(np.flatnonzero(invalid)[0])
            failed = int(active_ordinals[failed_position])
            count = int(counts[failed_position])
            adjacent = [] if count == 0 else [int(owner_first[failed])]
            if count >= 2:
                adjacent.append(int(owner_second[failed]))
            raise ValueError(
                f"facet {failed} cannot derive a canonical role from volume adjacency {adjacent}"
            )
    return roles.tolist()


_MESHIO_FACET_TYPES = {"triangle": "tri3", "quad": "quad4"}
_MESHIO_IGNORED_LOWER_DIM_ELEMENTS: dict[str, tuple[int, int, int]] = {
    "vertex": (0, 1, 1),
    "line": (1, 1, 2),
    "line3": (1, 2, 3),
}


def _reject_unsupported_meshio_elements(mesh: Any) -> None:
    """Reject every non-empty cell block not representable by MeshData."""
    for cell_block in getattr(mesh, "cells", []):
        cell_type = str(getattr(cell_block, "type", "unknown"))
        data = np.asarray(getattr(cell_block, "data", []))
        if data.size == 0:
            continue
        metadata = _MESHIO_SUPPORTED_ELEMENTS.get(cell_type)
        if metadata is not None:
            continue
        if cell_type in _MESHIO_IGNORED_LOWER_DIM_ELEMENTS:
            continue
        dimension = 3 if cell_type in {"hexahedron", "prism", "pyramid", "wedge", "tetra10"} else 2
        order = 2 if any(token in cell_type for token in ("10", "6", "20", "27", "18", "15", "9")) else 1
        arity = int(data.shape[1]) if data.ndim == 2 else int(data.size)
        raise UnsupportedGmshElementError(
            element_type=cell_type,
            name=cell_type,
            dimension=dimension,
            order=order,
            arity=arity,
            primary_arity=arity,
            context="mesh file import",
        )


def _meshio_typed_topology(
    mesh: Any,
    type_map: dict[str, str],
    *, preserve_physical_tags: bool = False,
) -> tuple[list[str], NDArray[np.int64], NDArray[np.int32], NDArray[np.uint32]]:
    markers_by_type = {
        source_type: _meshio_cell_markers(mesh, cell_type=source_type, preserve_physical_tags=preserve_physical_tags)
        for source_type in type_map
    }
    marker_offsets = {source_type: 0 for source_type in type_map}
    types: list[str] = []
    offsets = [0]
    nodes: list[int] = []
    markers: list[int] = []
    for block in getattr(mesh, "cells", []):
        source_type = str(getattr(block, "type", ""))
        canonical_type = type_map.get(source_type)
        if canonical_type is None:
            continue
        data = np.asarray(block.data, dtype=np.int32)
        type_markers = markers_by_type[source_type]
        marker_offset = marker_offsets[source_type]
        for local_index, row in enumerate(data):
            types.append(canonical_type)
            nodes.extend(int(node) for node in row)
            offsets.append(len(nodes))
            markers.append(int(type_markers[marker_offset + local_index]))
        marker_offsets[source_type] += len(data)
    return (
        types,
        np.asarray(offsets, dtype=np.int64),
        np.asarray(nodes, dtype=np.int32),
        np.asarray(markers, dtype=np.uint32),
    )


def _compact_uncertified_volume_nodes(mesh: MeshData) -> MeshData:
    """Drop Gmsh construction points outside the extracted volume topology.

    Run before certification. Keep surviving node order and owner IDs, and
    remap volume and boundary connectivity together. Periodic mappings and
    previously issued certificates require their own explicit rebinding.
    """
    used = np.zeros(mesh.n_nodes, dtype=np.bool_)
    used[mesh.cell_nodes] = True
    if np.all(used):
        return mesh
    if (
        mesh.periodic_boundary_pairs
        or mesh.periodic_node_pairs
        or mesh.periodic_mesh_certificate is not None
        or mesh.mixed_layer_topology_certificate is not None
    ):
        raise ValueError("volume node compaction must precede periodic mapping and certification")
    if np.any(~used[mesh.facet_nodes]):
        raise ValueError("boundary facet references a node outside the volume topology")
    retained = np.flatnonzero(used)
    remap = np.full(mesh.n_nodes, -1, dtype=np.int32)
    remap[retained] = np.arange(retained.size, dtype=np.int32)
    vertex_identity = None
    if mesh.vertex_identity is not None:
        vertex_identity = dict(mesh.vertex_identity)
        vertex_ids = mesh.vertex_identity["vertex_ids"]
        vertex_identity["vertex_ids"] = [vertex_ids[int(index)] for index in retained]
    emit_progress(
        f"Gmsh: discarded {mesh.n_nodes - retained.size} construction nodes "
        "not referenced by volume cells"
    )
    return replace(
        mesh,
        nodes=mesh.nodes[retained],
        cell_nodes=remap[mesh.cell_nodes],
        facet_nodes=remap[mesh.facet_nodes],
        vertex_identity=vertex_identity,
    )


def _extract_mesh_data(
    gmsh: Any,
    quality: MeshQualityReport | None = None,
    has_physical_groups: bool = False,
    per_domain_quality: dict[int, MeshQualityReport] | None = None,
    periodic_pair_specs: list[dict[str, object]] | None = None,
    provisional_interface_markers: set[int] | None = None,
    boundary_role_markers: tuple[int, int] | None = None,
    volume_cell_ranges: dict[int, tuple[int, int, int]] | None = None,
) -> MeshData:
    emit_progress("Gmsh: extracting mesh data")
    node_tags, coords, _ = gmsh.model.mesh.getNodes()
    if len(node_tags) == 0:
        raise ValueError("gmsh produced an empty node set")

    node_index, node_lookup = _build_node_lookup(node_tags)
    nodes = np.asarray(coords, dtype=np.float64).reshape(-1, 3)

    # Validate the complete topology, including ungrouped entities, before
    # region-aware extraction can silently skip an unsupported block.
    _validate_gmsh_element_blocks(gmsh, dimension=3)
    _validate_gmsh_element_blocks(gmsh, dimension=2)

    extracted_element_tags: list[int] = []

    if has_physical_groups:
        # ── Region-aware extraction via physical groups ──
        physical_names_3d = {
            int(phys_tag): gmsh.model.getPhysicalName(3, int(phys_tag))
            for _dim, phys_tag in gmsh.model.getPhysicalGroups(dim=3)
        }
        physical_names_2d = {
            int(phys_tag): gmsh.model.getPhysicalName(2, int(phys_tag))
            for _dim, phys_tag in gmsh.model.getPhysicalGroups(dim=2)
        }
        cell_types: list[str] = []
        cell_offset_blocks: list[NDArray[np.int64]] = []
        cell_node_blocks: list[NDArray[np.int32]] = []
        marker_blocks: list[NDArray[np.int32]] = []
        extracted_tag_blocks: list[NDArray[np.int64]] = []
        cell_node_offset = 0
        for _dim, phys_tag in gmsh.model.getPhysicalGroups(dim=3):
            semantic_marker = _semantic_marker_from_name(
                physical_names_3d.get(int(phys_tag)),
                int(phys_tag),
            )
            entities = gmsh.model.getEntitiesForPhysicalGroup(3, phys_tag)
            for entity in entities:
                ordinal_start = len(cell_types)
                elem_types, elem_tags, node_ids = gmsh.model.mesh.getElements(3, entity)
                for etype, tags, nids in zip(elem_types, elem_tags, node_ids):
                    num_nodes, kind = _gmsh_element_properties(
                        gmsh,
                        int(etype),
                        dimension=3,
                        supported=SUPPORTED_VOLUME_ELEMENTS,
                        context="volume extraction",
                    )
                    block_nodes = _canonical_gmsh_connectivity(
                        int(etype), nids, node_index, node_lookup
                    )
                    block_count = int(block_nodes.shape[0])
                    if block_count == 0:
                        continue
                    cell_types.extend([kind] * block_count)
                    cell_node_blocks.append(block_nodes.reshape(-1))
                    cell_offset_blocks.append(
                        cell_node_offset
                        + np.arange(
                            num_nodes,
                            (block_count + 1) * num_nodes,
                            num_nodes,
                            dtype=np.int64,
                        )
                    )
                    marker_blocks.append(
                        np.full(block_count, semantic_marker, dtype=np.uint32)
                    )
                    extracted_tag_blocks.append(
                        np.asarray(tags, dtype=np.int64).reshape(-1)
                    )
                    cell_node_offset += block_count * num_nodes
                if volume_cell_ranges is not None:
                    # MeshData assigns global ordinals in this exact extraction order.
                    if int(entity) in volume_cell_ranges:
                        raise ValueError(f"OCC volume {entity} belongs to multiple physical groups")
                    volume_cell_ranges[int(entity)] = (
                        ordinal_start, len(cell_types) - ordinal_start, int(semantic_marker),
                    )

        facet_types: list[str] = []
        facet_offset_blocks: list[NDArray[np.int64]] = []
        facet_node_blocks: list[NDArray[np.int32]] = []
        facet_marker_blocks: list[NDArray[np.int32]] = []
        facet_node_offset = 0
        for _dim, phys_tag in gmsh.model.getPhysicalGroups(dim=2):
            semantic_marker = _semantic_marker_from_name(
                physical_names_2d.get(int(phys_tag)),
                int(phys_tag),
            )
            entities = gmsh.model.getEntitiesForPhysicalGroup(2, phys_tag)
            for entity in entities:
                elem_types, _elem_tags, node_ids = gmsh.model.mesh.getElements(2, entity)
                for etype, nids in zip(elem_types, node_ids):
                    num_nodes, kind = _gmsh_element_properties(
                        gmsh,
                        int(etype),
                        dimension=2,
                        supported=SUPPORTED_BOUNDARY_ELEMENTS,
                        context="boundary extraction",
                    )
                    block_nodes = _canonical_gmsh_connectivity(
                        int(etype), nids, node_index, node_lookup
                    )
                    block_count = int(block_nodes.shape[0])
                    if block_count == 0:
                        continue
                    facet_types.extend([kind] * block_count)
                    facet_node_blocks.append(block_nodes.reshape(-1))
                    facet_offset_blocks.append(
                        facet_node_offset
                        + np.arange(
                            num_nodes,
                            (block_count + 1) * num_nodes,
                            num_nodes,
                            dtype=np.int64,
                        )
                    )
                    facet_marker_blocks.append(
                        np.full(block_count, semantic_marker, dtype=np.uint32)
                    )
                    facet_node_offset += block_count * num_nodes

        extracted_element_tags = (
            np.concatenate(extracted_tag_blocks).astype(np.int64, copy=False).tolist()
            if extracted_tag_blocks
            else []
        )
        cell_offsets_array = (
            np.concatenate([np.array([0], dtype=np.int64), *cell_offset_blocks])
            if cell_offset_blocks
            else np.zeros(1, dtype=np.int64)
        )
        cell_nodes_array = (
            np.concatenate(cell_node_blocks).astype(np.int32, copy=False)
            if cell_node_blocks
            else np.zeros(0, dtype=np.int32)
        )
        element_markers = (
            np.concatenate(marker_blocks).astype(np.uint32, copy=False)
            if marker_blocks
            else np.zeros(0, dtype=np.uint32)
        )
        facet_offsets_array = (
            np.concatenate([np.array([0], dtype=np.int64), *facet_offset_blocks])
            if facet_offset_blocks
            else np.zeros(1, dtype=np.int64)
        )
        facet_nodes_array = (
            np.concatenate(facet_node_blocks).astype(np.int32, copy=False)
            if facet_node_blocks
            else np.zeros(0, dtype=np.int32)
        )
        boundary_markers = (
            np.concatenate(facet_marker_blocks).astype(np.uint32, copy=False)
            if facet_marker_blocks
            else np.zeros(0, dtype=np.uint32)
        )
    else:
        # ── Legacy single-region path ──
        element_blocks = gmsh.model.mesh.getElements(dim=3)
        for block in element_blocks[1]:
            extracted_element_tags.extend(int(tag) for tag in block)
        cell_types, cell_offsets_array, cell_nodes_array = _extract_gmsh_typed_connectivity(
            gmsh, element_blocks, node_index, dimension=3
        )

        boundary_blocks = gmsh.model.mesh.getElements(dim=2)
        facet_types, facet_offsets_array, facet_nodes_array = _extract_gmsh_typed_connectivity(
            gmsh, boundary_blocks, node_index, dimension=2
        )

        element_markers = np.ones(len(cell_types), dtype=np.uint32)
        boundary_markers = np.ones(len(facet_types), dtype=np.uint32)
        if periodic_pair_specs:
            if any(kind != "tet4" for kind in cell_types) or any(
                kind != "tri3" for kind in facet_types
            ):
                raise ValueError(
                    "mixed topology with periodic pairs is not qualified; periodic extraction requires tet4/tri3"
                )
            boundary_markers = _extract_periodic_surface_markers(
                gmsh,
                node_index,
                facet_nodes_array.reshape((-1, 3)),
                periodic_pair_specs,
            )

    if provisional_interface_markers:
        if not _is_tet4_provisional_interface_topology(cell_types):
            raise ValueError(
                "provisional interface extraction is restricted to the "
                "tet4 frozen-air workflow"
            )
        (
            facet_types,
            facet_offsets_array,
            facet_nodes_array,
            boundary_markers,
        ) = _drop_unattached_provisional_facets(
            cell_types,
            cell_offsets_array,
            cell_nodes_array,
            facet_types,
            facet_offsets_array,
            facet_nodes_array,
            boundary_markers,
            provisional_interface_markers,
        )

    # Compact away unreferenced 0D geometric construction nodes (e.g. Gmsh
    # Circle arc centers emitted by shared-GEO ring/antidot geometries) that
    # belong to no volume cell or boundary facet and would otherwise receive
    # zero FEM projection mass during recovery.
    if nodes.shape[0] > 0 and (cell_nodes_array.size > 0 or facet_nodes_array.size > 0):
        used_mask = np.zeros(nodes.shape[0], dtype=bool)
        if cell_nodes_array.size > 0:
            used_mask[cell_nodes_array] = True
        if facet_nodes_array.size > 0:
            used_mask[facet_nodes_array] = True
        if not bool(np.all(used_mask)):
            kept_indices = np.flatnonzero(used_mask)
            remap = np.full(nodes.shape[0], -1, dtype=np.int32)
            remap[kept_indices] = np.arange(kept_indices.size, dtype=np.int32)
            nodes = nodes[kept_indices]
            node_tags = np.asarray(node_tags, dtype=np.int64)[kept_indices]
            node_index, _ = _build_node_lookup(node_tags)
            if cell_nodes_array.size > 0:
                cell_nodes_array = remap[cell_nodes_array]
            if facet_nodes_array.size > 0:
                facet_nodes_array = remap[facet_nodes_array]

    aligned_quality = _align_quality_report_to_element_tags(
        quality,
        extracted_element_tags,
    )
    tet4_only = all(kind == "tet4" for kind in cell_types)
    elements = cell_nodes_array.reshape((-1, 4)) if tet4_only else None
    aligned_per_domain_quality = (
        build_per_domain_quality_from_mesh_arrays(
            nodes,
            elements,
            element_markers,
            aligned_quality,
        )
        if aligned_quality is not None and elements is not None
        else per_domain_quality
    )
    if periodic_pair_specs:
        if not tet4_only or any(kind != "tri3" for kind in facet_types):
            raise ValueError(
                "mixed topology with periodic pairs is not qualified; periodic extraction requires tet4/tri3"
            )
        _orient_periodic_boundary_faces(
            nodes,
            elements,
            facet_nodes_array.reshape((-1, 3)),
            boundary_markers,
            periodic_pair_specs,
        )
    periodic_boundary_pairs, periodic_node_pairs = _extract_periodic_pairs(
        gmsh,
        node_index,
        periodic_pair_specs or [],
    )

    facet_roles = _derive_facet_roles(
        cell_types,
        cell_offsets_array,
        cell_nodes_array,
        element_markers,
        facet_offsets_array,
        facet_nodes_array,
        boundary_markers,
        periodic_markers={
            int(marker)
            for spec in (periodic_pair_specs or [])
            for marker in (spec.get("marker_a"), spec.get("marker_b"))
            if marker is not None
        },
        provisional_interface_markers=provisional_interface_markers,
        boundary_role_markers=boundary_role_markers,
    )
    vertex_ids = list(node_tags)
    if cell_nodes_array.size > 0:
        used_nodes = np.unique(cell_nodes_array)
        if used_nodes.size < nodes.shape[0]:
            used_mask = np.zeros(nodes.shape[0], dtype=bool)
            used_mask[used_nodes] = True
            facets_covered = (
                facet_nodes_array.size == 0 or bool(np.all(used_mask[facet_nodes_array]))
            )
            periodic_covered = all(
                used_mask[int(pair["node_a"])] and used_mask[int(pair["node_b"])]
                for pair in periodic_node_pairs
            )
            if facets_covered and periodic_covered:
                old_to_new = np.full(nodes.shape[0], -1, dtype=np.int32)
                old_to_new[used_nodes] = np.arange(used_nodes.size, dtype=np.int32)
                nodes = nodes[used_nodes]
                vertex_ids = [vertex_ids[int(idx)] for idx in used_nodes]
                cell_nodes_array = old_to_new[cell_nodes_array]
                if facet_nodes_array.size > 0:
                    facet_nodes_array = old_to_new[facet_nodes_array]
                if periodic_node_pairs:
                    periodic_node_pairs = [
                        {
                            **pair,
                            "node_a": int(old_to_new[int(pair["node_a"])]),
                            "node_b": int(old_to_new[int(pair["node_b"])]),
                        }
                        for pair in periodic_node_pairs
                    ]
    return MeshData(
        nodes=nodes,
        vertex_identity={
            "schema_version": "mesh_vertex_identity.v1",
            "issuer": "gmsh_node_tags.v1",
            "vertex_ids": vertex_ids,
        },
        cell_types=cell_types,
        cell_offsets=cell_offsets_array,
        cell_nodes=cell_nodes_array,
        element_markers=element_markers,
        facet_types=facet_types,
        facet_roles=facet_roles,
        facet_offsets=facet_offsets_array,
        facet_nodes=facet_nodes_array,
        boundary_markers=boundary_markers,
        cell_global_ordinals=np.arange(len(cell_types), dtype=np.int64),
        facet_global_ordinals=np.arange(len(facet_types), dtype=np.int64),
        periodic_boundary_pairs=periodic_boundary_pairs,
        periodic_node_pairs=periodic_node_pairs,
        quality=aligned_quality,
        per_domain_quality=aligned_per_domain_quality,
    )


def _orient_periodic_boundary_faces(
    nodes: np.ndarray,
    elements: np.ndarray,
    boundary_faces: np.ndarray,
    boundary_markers: np.ndarray,
    periodic_pair_specs: list[dict[str, object]],
) -> None:
    """Orient periodic outer faces away from their owning tetrahedron.

    Gmsh may return a periodic surface's triangle winding in the same local
    direction on both translated copies.  The v6 certificate intentionally
    checks opposed outward normals, so normalize only the explicitly periodic
    boundary faces against the adjacent volume element before publishing the
    mesh IR.
    """
    periodic_markers = {
        int(spec["marker_a"])
        for spec in periodic_pair_specs
    } | {
        int(spec["marker_b"])
        for spec in periodic_pair_specs
    }
    if not periodic_markers or boundary_faces.size == 0 or elements.size == 0:
        return
    face_owner: dict[tuple[int, int, int], int] = {}
    for element_index, element in enumerate(elements):
        for opposite in range(4):
            face = tuple(
                int(element[index])
                for index in range(4)
                if index != opposite
            )
            face_owner.setdefault(tuple(sorted(face)), element_index)
    for index, (face, marker) in enumerate(zip(boundary_faces, boundary_markers, strict=False)):
        if int(marker) not in periodic_markers:
            continue
        owner_index = face_owner.get(tuple(sorted(int(node) for node in face)))
        if owner_index is None:
            continue
        element = elements[owner_index]
        opposite = next(
            (int(node) for node in element if int(node) not in {int(value) for value in face}),
            None,
        )
        if opposite is None:
            continue
        a, b, c = (nodes[int(node)] for node in face)
        normal = np.cross(b - a, c - a)
        if float(np.dot(normal, nodes[opposite] - a)) > 0.0:
            boundary_faces[index, 1], boundary_faces[index, 2] = (
                boundary_faces[index, 2],
                boundary_faces[index, 1],
            )
    return None


def certify_extracted_periodic_mesh(
    nodes: NDArray[np.float64],
    boundary_faces: NDArray[np.int32],
    boundary_markers: NDArray[np.uint32],
    periodic_boundary_pairs: list[dict[str, object]],
    periodic_node_pairs: list[dict[str, object]],
) -> dict[str, object]:
    """Certify periodic topology after Gmsh extraction.

    Gmsh's ``setPeriodic`` relation is only input evidence.  This verifier
    checks the extracted node bijection, translated face vertex sets,
    opposite face orientation, and multi-axis corner/edge commutation before
    the mesh is handed to the Rust v6 certificate builder.
    """
    coordinates = np.asarray(nodes, dtype=np.float64)
    faces = np.asarray(boundary_faces, dtype=np.int32)
    markers = np.asarray(boundary_markers, dtype=np.uint32)
    if faces.ndim != 2 or faces.shape[1] != 3 or markers.shape != (faces.shape[0],):
        raise ValueError("periodic certificate requires triangular boundary faces and markers")
    if not periodic_boundary_pairs:
        raise ValueError("periodic certificate requires boundary pair metadata")

    maps: dict[str, dict[int, int]] = {}
    for raw_pair in periodic_node_pairs:
        pair_id = str(raw_pair.get("pair_id", "")).strip()
        if not pair_id:
            raise ValueError("periodic node pair has an empty pair_id")
        node_a = int(raw_pair.get("node_a", -1))
        node_b = int(raw_pair.get("node_b", -1))
        if node_a < 0 or node_b < 0 or node_a >= len(coordinates) or node_b >= len(coordinates):
            raise ValueError(f"periodic node pair '{pair_id}' references an invalid node")
        mapping = maps.setdefault(pair_id, {})
        previous = mapping.get(node_a)
        if previous is not None and previous != node_b:
            raise ValueError(f"periodic node bijection for '{pair_id}' has conflicting source mapping")
        if node_b in mapping.values() and previous != node_b:
            raise ValueError(f"periodic node bijection for '{pair_id}' has duplicate destination mapping")
        mapping[node_a] = node_b

    marker_faces: dict[int, list[int]] = {}
    for index, marker in enumerate(markers.tolist()):
        marker_faces.setdefault(int(marker), []).append(index)

    pair_ids: set[str] = set()
    for raw_pair in periodic_boundary_pairs:
        pair_id = str(raw_pair.get("pair_id", "")).strip()
        marker_a = int(raw_pair.get("marker_a", -1))
        marker_b = int(raw_pair.get("marker_b", -1))
        mapping = maps.get(pair_id)
        if mapping is None:
            raise ValueError(f"periodic face pair '{pair_id}' has no extracted node bijection")
        source_faces = marker_faces.get(marker_a, [])
        destination_faces = marker_faces.get(marker_b, [])
        if not source_faces or len(source_faces) != len(destination_faces):
            raise ValueError(
                f"periodic face bijection for '{pair_id}' is incomplete: "
                f"{len(source_faces)} source faces vs {len(destination_faces)} destination faces"
            )
        destination_by_vertices = {
            frozenset(int(node) for node in faces[index]): index
            for index in destination_faces
        }
        if len(destination_by_vertices) != len(destination_faces):
            raise ValueError(f"periodic face bijection for '{pair_id}' has duplicate destination faces")
        translation = np.asarray(raw_pair.get("translation", [0.0, 0.0, 0.0]), dtype=np.float64)
        if translation.shape != (3,) or not np.all(np.isfinite(translation)):
            raise ValueError(f"periodic face pair '{pair_id}' has an invalid translation")
        tolerance = float(raw_pair.get("tolerance_m", 0.0))
        if not np.isfinite(tolerance) or tolerance < 0.0:
            raise ValueError(f"periodic face pair '{pair_id}' has an invalid tolerance")
        tolerance = max(tolerance, np.finfo(np.float64).eps * max(1.0, float(np.ptp(coordinates))))
        for node_a, node_b in mapping.items():
            residual = float(np.max(np.abs(coordinates[node_a] + translation - coordinates[node_b])))
            if residual > tolerance:
                raise ValueError(
                    f"periodic node translation residual for '{pair_id}' is {residual:.3e}, "
                    f"above tolerance {tolerance:.3e}"
                )
        for source_index in source_faces:
            source_face = faces[source_index]
            mapped_vertices = frozenset(mapping.get(int(node), -1) for node in source_face)
            if -1 in mapped_vertices or mapped_vertices not in destination_by_vertices:
                raise ValueError(f"periodic face bijection for '{pair_id}' is incomplete")
            destination_index = destination_by_vertices[mapped_vertices]
            source_normal = np.cross(
                coordinates[source_face[1]] - coordinates[source_face[0]],
                coordinates[source_face[2]] - coordinates[source_face[0]],
            )
            destination_face = faces[destination_index]
            destination_normal = np.cross(
                coordinates[destination_face[1]] - coordinates[destination_face[0]],
                coordinates[destination_face[2]] - coordinates[destination_face[0]],
            )
            source_norm = float(np.linalg.norm(source_normal))
            destination_norm = float(np.linalg.norm(destination_normal))
            if source_norm == 0.0 or destination_norm == 0.0 or float(np.dot(source_normal, destination_normal)) >= 0.0:
                raise ValueError(f"periodic face normals for '{pair_id}' are not mirrored")
        pair_ids.add(pair_id)

    ordered_pair_ids = sorted(pair_ids)
    for left_index, left_id in enumerate(ordered_pair_ids):
        for right_id in ordered_pair_ids[left_index + 1 :]:
            left_map = maps[left_id]
            right_map = maps[right_id]
            shared_sources = set(left_map).intersection(right_map)
            for source in shared_sources:
                left_then_right = right_map.get(left_map[source])
                right_then_left = left_map.get(right_map[source])
                if left_then_right is None or right_then_left is None or left_then_right != right_then_left:
                    raise ValueError(
                        f"periodic edge/corner closure does not commute for '{left_id}' and '{right_id}'"
                    )

    topology_digest = hashlib.sha256(
        np.ascontiguousarray(coordinates).tobytes()
        + np.ascontiguousarray(faces).tobytes()
        + np.ascontiguousarray(markers).tobytes()
    ).hexdigest()
    return {
        "schema_version": "periodic_mesh_certificate.v6",
        "certificate_status": "accepted",
        "axis_pair_count": len(pair_ids),
        "node_pair_count": len(periodic_node_pairs),
        "face_pair_count": len(periodic_boundary_pairs),
        "corner_edge_cycle_unique": True,
        "topology_fingerprint": f"sha256:{topology_digest}",
    }


def _extract_periodic_surface_markers(
    gmsh: Any,
    node_index: dict[int, int],
    boundary_faces: NDArray[np.int32],
    periodic_pair_specs: list[dict[str, object]],
) -> NDArray[np.int32]:
    """Recover periodic surface markers for legacy non-physical extraction."""
    surface_markers: dict[int, int] = {}
    for spec in periodic_pair_specs:
        for surface_key, marker_key in (("master_tag", "marker_a"), ("slave_tag", "marker_b")):
            surface_tag = int(spec[surface_key])
            marker = int(spec.get(marker_key, surface_tag))
            previous = surface_markers.get(surface_tag)
            if previous is not None and previous != marker:
                raise ValueError(f"periodic surface {surface_tag} has conflicting extracted markers")
            surface_markers[surface_tag] = marker

    marker_by_face: dict[tuple[int, int, int], int] = {}
    for surface_tag, marker in surface_markers.items():
        element_blocks = gmsh.model.mesh.getElements(2, surface_tag)
        for element_type, node_blocks in zip(element_blocks[0], element_blocks[2], strict=False):
            arity, _ = _gmsh_element_properties(
                gmsh,
                int(element_type),
                dimension=2,
                supported=SUPPORTED_BOUNDARY_ELEMENTS,
                context="periodic surface extraction",
            )
            flat = [node_index[int(tag)] for tag in node_blocks]
            for start in range(0, len(flat), arity):
                face = tuple(sorted(flat[start : start + arity]))
                if len(face) != 3:
                    raise ValueError(f"periodic surface {surface_tag} produced a non-triangular face")
                previous = marker_by_face.get(face)
                if previous is not None and previous != marker:
                    raise ValueError(f"periodic face {face} belongs to conflicting surfaces")
                marker_by_face[face] = marker

    markers = np.ones(boundary_faces.shape[0], dtype=np.uint32)
    for index, face in enumerate(boundary_faces):
        markers[index] = marker_by_face.get(tuple(sorted(int(node) for node in face)), 1)
    return markers


def _extract_periodic_pairs(
    gmsh: Any,
    node_index: dict[int, int],
    periodic_pair_specs: list[dict[str, object]],
) -> tuple[list[dict[str, object]], list[dict[str, object]]]:
    if not periodic_pair_specs:
        return [], []

    boundary_pairs: list[dict[str, object]] = []
    seen_boundary_pairs: set[tuple[str, int, int]] = set()
    node_pairs: list[dict[str, object]] = []
    seen_nodes: set[tuple[str, int, int]] = set()

    for spec in periodic_pair_specs:
        pair_id = str(spec.get("pair_id", "")).strip()
        if not pair_id:
            continue
        slave_tag = int(spec["slave_tag"])
        master_tag = int(spec["master_tag"])
        try:
            tag_master, node_tags, node_tags_master, _affine = gmsh.model.mesh.getPeriodicNodes(  # type: ignore[attr-defined]
                2,
                slave_tag,
            )
        except Exception as exc:  # pragma: no cover - depends on gmsh diagnostics
            raise ValueError(
                f"gmsh did not provide periodic node pairs for '{pair_id}' surface {slave_tag}"
            ) from exc
        if int(tag_master) != master_tag:
            raise ValueError(
                f"gmsh periodic pair '{pair_id}' mapped surface {slave_tag} to master "
                f"{int(tag_master)}, expected {master_tag}"
            )
        if len(node_tags) != len(node_tags_master) or len(node_tags) == 0:
            raise ValueError(
                f"gmsh periodic pair '{pair_id}' has no node correspondence"
            )
        marker_a = int(spec.get("marker_a", master_tag))
        marker_b = int(spec.get("marker_b", slave_tag))
        boundary_key = (pair_id, marker_a, marker_b)
        if boundary_key not in seen_boundary_pairs:
            seen_boundary_pairs.add(boundary_key)
            boundary_pairs.append(
                {
                    "pair_id": pair_id,
                    "marker_a": marker_a,
                    "marker_b": marker_b,
                    **(
                        {"axis_hint": str(spec["axis_hint"])}
                        if spec.get("axis_hint") is not None
                        else {}
                    ),
                    "translation": list(spec.get("translation", [0.0, 0.0, 0.0])),
                    "tolerance_m": float(spec.get("tolerance_m", 0.0)),
                }
            )
        for slave_node_tag, master_node_tag in zip(node_tags, node_tags_master, strict=False):
            node_a = node_index.get(int(master_node_tag))
            node_b = node_index.get(int(slave_node_tag))
            if node_a is None or node_b is None or node_a == node_b:
                continue
            key = (pair_id, node_a, node_b)
            if key in seen_nodes:
                continue
            seen_nodes.add(key)
            node_pairs.append(
                {
                    "pair_id": pair_id,
                    "node_a": node_a,
                    "node_b": node_b,
                }
            )

    # Gmsh does not guarantee the order of node correspondences returned by
    # getPeriodicNodes().  Pair ordering is part of the MeshIR/topology
    # fingerprint, so canonicalize it before the mesh crosses the Python
    # boundary; otherwise identical CPU/GPU meshes acquire different
    # certificates solely because they were generated in separate processes.
    node_pairs.sort(
        key=lambda pair: (
            str(pair["pair_id"]),
            int(pair["node_a"]),
            int(pair["node_b"]),
        )
    )
    boundary_pairs.sort(
        key=lambda pair: (
            str(pair["pair_id"]),
            int(pair["marker_a"]),
            int(pair["marker_b"]),
        )
    )
    return boundary_pairs, node_pairs


def _align_quality_report_to_element_tags(
    quality: MeshQualityReport | None,
    extracted_element_tags: list[int],
) -> MeshQualityReport | None:
    """Align per-element Gmsh quality arrays to the extracted MeshData element order."""
    if quality is None:
        return None
    source_tags = quality.element_tags
    per_element_channels = {
        name: values
        for name, values in (
            ("element_sicn", quality.element_sicn),
            ("element_gamma", quality.element_gamma),
            ("element_volume", quality.element_volume),
        )
        if values is not None
    }
    if not source_tags:
        if per_element_channels:
            raise GmshQualityExtractionError(
                channel="element_tags",
                expected_count=len(extracted_element_tags),
                actual_count=0,
                reason="per-element quality channels have no element-tag identity",
            )
        return quality
    if len(set(int(tag) for tag in source_tags)) != len(source_tags):
        raise GmshQualityExtractionError(
            channel="element_tags",
            expected_count=len(source_tags),
            actual_count=len(source_tags),
            reason="quality element tags contain duplicates",
        )
    if len(set(int(tag) for tag in extracted_element_tags)) != len(extracted_element_tags):
        raise GmshQualityExtractionError(
            channel="element_tags",
            expected_count=len(extracted_element_tags),
            actual_count=len(extracted_element_tags),
            reason="extracted element tags contain duplicates",
        )
    for channel, values in per_element_channels.items():
        if len(values) != len(source_tags):
            raise GmshQualityExtractionError(
                channel=channel,
                expected_count=len(source_tags),
                actual_count=len(values),
                reason=f"per-element channel length does not match element_tags",
            )
    if len(source_tags) != len(extracted_element_tags):
        raise GmshQualityExtractionError(
            channel="element_tags",
            expected_count=len(extracted_element_tags),
            actual_count=len(source_tags),
        )
    if source_tags == extracted_element_tags:
        return quality

    source_set = {int(tag) for tag in source_tags}
    extracted_set = {int(tag) for tag in extracted_element_tags}
    if source_set != extracted_set:
        missing = sorted(extracted_set - source_set)
        extra = sorted(source_set - extracted_set)
        raise GmshQualityExtractionError(
            channel="element_tags",
            expected_count=len(extracted_element_tags),
            actual_count=len(source_tags),
            reason=(
                "quality/extraction tag sets differ; "
                f"missing_in_quality={missing[:8]}, extra_in_quality={extra[:8]}"
            ),
        )

    tag_to_index = {int(tag): index for index, tag in enumerate(source_tags)}
    order = [tag_to_index[int(tag)] for tag in extracted_element_tags]

    def reorder(values: list[float] | None) -> list[float] | None:
        if values is None or len(values) != len(order):
            return values
        return [float(values[index]) for index in order]

    return replace(
        quality,
        element_sicn=reorder(quality.element_sicn),
        element_gamma=reorder(quality.element_gamma),
        element_volume=reorder(quality.element_volume),
        element_tags=[int(tag) for tag in extracted_element_tags],
    )


def _tetra_abs_volumes(
    nodes: NDArray[np.float64],
    elements: NDArray[np.int32],
) -> NDArray[np.float64]:
    if elements.size == 0:
        return np.zeros(0, dtype=np.float64)
    pts = nodes[elements]
    signed = np.einsum(
        "ij,ij->i",
        pts[:, 1] - pts[:, 0],
        np.cross(pts[:, 2] - pts[:, 0], pts[:, 3] - pts[:, 0]),
    ) / 6.0
    return np.abs(signed)


_REGULAR_TET4_REF_INV = np.linalg.inv(
    np.asarray(
        [
            [1.0, 0.5, 0.5],
            [0.0, np.sqrt(3.0) / 2.0, np.sqrt(3.0) / 6.0],
            [0.0, 0.0, np.sqrt(2.0 / 3.0)],
        ],
        dtype=np.float64,
    )
)


def _tet4_gmsh_quality_arrays(
    nodes: NDArray[np.float64],
    elements: NDArray[np.int32],
) -> tuple[NDArray[np.float64], NDArray[np.float64], NDArray[np.float64]]:
    """Compute exact Gmsh-equivalent ``minSICN``, ``gamma``, and ``volume`` for tet4 cells.

    For linear tetrahedra:
      - ``volume`` is the signed element volume ``det(J) / 6``.
      - ``minSICN`` is the signed inverse condition number of ``S = J @ W_ideal^-1``:
        ``3 * det(S) / (||S||_F * ||cof(S)||_F)``.
      - ``gamma`` is ``3 * r_in / R_circ = 54 * |V|^2 / (A_surface * sqrt(heron))``.
    """
    coords = np.asarray(nodes, dtype=np.float64)
    conn = np.asarray(elements, dtype=np.int64)
    if conn.ndim != 2 or conn.shape[1] != 4:
        raise ValueError("tet4 quality recertification requires (N, 4) connectivity")
    if conn.shape[0] == 0:
        empty = np.zeros(0, dtype=np.float64)
        return empty, empty, empty

    p0 = coords[conn[:, 0]]
    p1 = coords[conn[:, 1]]
    p2 = coords[conn[:, 2]]
    p3 = coords[conn[:, 3]]

    e01 = p1 - p0
    e02 = p2 - p0
    e03 = p3 - p0
    e12 = p2 - p1
    e13 = p3 - p1
    e23 = p3 - p2

    c02_03 = np.cross(e02, e03)
    det_j = np.einsum("ij,ij->i", e01, c02_03)
    signed_vol = det_j / 6.0

    # Scaled inverse condition number (exact Gmsh minSICN for linear tet4).
    jac = np.stack([e01, e02, e03], axis=2)
    s_mat = jac @ _REGULAR_TET4_REF_INV
    s0 = s_mat[:, :, 0]
    s1 = s_mat[:, :, 1]
    s2 = s_mat[:, :, 2]
    cof0 = np.cross(s1, s2)
    cof1 = np.cross(s2, s0)
    cof2 = np.cross(s0, s1)
    det_s = np.einsum("ij,ij->i", s0, cof0)
    frob_s = np.sqrt(np.sum(s_mat * s_mat, axis=(1, 2)))
    frob_cof = np.sqrt(
        np.sum(cof0 * cof0, axis=1)
        + np.sum(cof1 * cof1, axis=1)
        + np.sum(cof2 * cof2, axis=1)
    )
    sicn_denom = frob_s * frob_cof
    sicn = np.full(conn.shape[0], np.nan, dtype=np.float64)
    valid_sicn = sicn_denom > 0.0
    sicn[valid_sicn] = (3.0 * det_s[valid_sicn]) / sicn_denom[valid_sicn]

    # Inscribed-to-circumscribed radius ratio (exact Gmsh gamma for linear tet4).
    area0 = 0.5 * np.linalg.norm(np.cross(e12, e13), axis=1)
    area1 = 0.5 * np.linalg.norm(c02_03, axis=1)
    area2 = 0.5 * np.linalg.norm(np.cross(e01, e03), axis=1)
    area3 = 0.5 * np.linalg.norm(np.cross(e01, e02), axis=1)
    surface_area = area0 + area1 + area2 + area3

    la = np.linalg.norm(e01, axis=1) * np.linalg.norm(e23, axis=1)
    lb = np.linalg.norm(e02, axis=1) * np.linalg.norm(e13, axis=1)
    lc = np.linalg.norm(e03, axis=1) * np.linalg.norm(e12, axis=1)
    semi = 0.5 * (la + lb + lc)
    heron = np.maximum(0.0, semi * (semi - la) * (semi - lb) * (semi - lc))
    gamma_denom = surface_area * np.sqrt(heron)
    abs_vol = np.abs(signed_vol)
    gamma = np.full(conn.shape[0], np.nan, dtype=np.float64)
    valid_gamma = (gamma_denom > 0.0) & (abs_vol > 0.0)
    gamma[valid_gamma] = (54.0 * (abs_vol[valid_gamma] ** 2)) / gamma_denom[valid_gamma]

    return sicn, gamma, signed_vol


def recertify_tet4_quality_reports(
    nodes: NDArray[np.float64],
    elements: NDArray[np.int32],
    element_markers: NDArray[np.uint32],
    *,
    source_quality: MeshQualityReport | None = None,
    keep_mask: NDArray[np.bool_] | None = None,
) -> tuple[MeshQualityReport, dict[int, MeshQualityReport]]:
    """Recompute certified Gmsh-equivalent global and per-domain quality for tet4 cells."""
    if source_quality is not None and source_quality.quality_source != "gmsh":
        raise ValueError(
            f"cannot recertify tet4 quality with non-gmsh quality_source={source_quality.quality_source!r}"
        )
    conn = np.asarray(elements, dtype=np.int32)
    markers = np.asarray(element_markers, dtype=np.uint32)
    if conn.ndim != 2 or conn.shape[1] != 4 or conn.shape[0] == 0:
        raise ValueError("tet4 quality recertification requires a non-empty (N, 4) element array")
    if markers.shape != (conn.shape[0],):
        raise ValueError("tet4 quality recertification element_markers length mismatch")

    sicn, gamma, vols = _tet4_gmsh_quality_arrays(nodes, conn)
    if not (np.all(np.isfinite(sicn)) and np.all(np.isfinite(gamma)) and np.all(np.isfinite(vols))):
        raise ValueError("recertified tet4 quality contains non-finite values")

    sicn_hist, _ = np.histogram(sicn, bins=20, range=(-1.0, 1.0))
    gamma_hist, _ = np.histogram(gamma, bins=20, range=(0.0, 1.0))
    families = np.full(conn.shape[0], "tet4", dtype=np.str_)
    quality_by_family = {
        "tet4": _gmsh_quality_family_summary("tet4", sicn, gamma),
    }

    retain_per_element = (
        source_quality is not None and source_quality.element_sicn is not None
    )
    retained_tags: list[int] | None = None
    if source_quality is not None and source_quality.element_tags is not None:
        if keep_mask is not None and len(source_quality.element_tags) == len(keep_mask):
            retained_tags = [
                int(tag)
                for tag, kept in zip(source_quality.element_tags, keep_mask, strict=True)
                if bool(kept)
            ]
        elif keep_mask is None and len(source_quality.element_tags) == conn.shape[0]:
            retained_tags = [int(tag) for tag in source_quality.element_tags]

    report = MeshQualityReport(
        n_elements=int(conn.shape[0]),
        sicn_min=float(np.min(sicn)),
        sicn_max=float(np.max(sicn)),
        sicn_mean=float(np.mean(sicn)),
        sicn_p5=float(np.percentile(sicn, 5)),
        sicn_histogram=sicn_hist.tolist(),
        gamma_min=float(np.min(gamma)),
        gamma_mean=float(np.mean(gamma)),
        gamma_histogram=gamma_hist.tolist(),
        volume_min=float(np.min(vols)),
        volume_max=float(np.max(vols)),
        volume_mean=float(np.mean(vols)),
        volume_std=float(np.std(vols)),
        avg_quality=float(np.mean(sicn)),
        element_sicn=sicn.tolist() if retain_per_element else None,
        element_gamma=(
            gamma.tolist()
            if (source_quality is not None and source_quality.element_gamma is not None)
            else None
        ),
        element_volume=(
            vols.tolist()
            if (source_quality is not None and source_quality.element_volume is not None)
            else None
        ),
        element_tags=retained_tags,
        quality_source="gmsh",
        gamma_element_count=int(conn.shape[0]),
        quality_by_family=quality_by_family,
    )
    per_domain = extract_per_domain_quality(markers, sicn, gamma, vols, families)
    return report, per_domain


def build_per_domain_quality_from_mesh_arrays(
    nodes: NDArray[np.float64],
    elements: NDArray[np.int32],
    element_markers: NDArray[np.uint32],
    quality: MeshQualityReport | None,
) -> dict[int, MeshQualityReport] | None:
    """Build per-domain quality from final mesh markers and aligned element arrays."""
    if quality is None or quality.element_sicn is None or quality.element_gamma is None:
        return None
    sicn = np.asarray(quality.element_sicn, dtype=np.float64)
    gamma = np.asarray(quality.element_gamma, dtype=np.float64)
    markers = np.asarray(element_markers, dtype=np.uint32)
    if sicn.size != elements.shape[0] or gamma.size != elements.shape[0] or markers.size != elements.shape[0]:
        return None
    volumes = (
        np.asarray(quality.element_volume, dtype=np.float64)
        if quality.element_volume is not None and len(quality.element_volume) == elements.shape[0]
        else _tetra_abs_volumes(nodes, elements)
    )
    return extract_per_domain_quality(markers, sicn, gamma, volumes)


def extract_per_domain_quality(
    element_markers: NDArray[np.uint32],
    sicn_values: NDArray[np.float64],
    gamma_values: NDArray[np.float64],
    volume_values: NDArray[np.float64],
    element_families: NDArray[np.str_] | None = None,
) -> dict[int, MeshQualityReport]:
    """Compute quality metrics grouped per domain (element marker).

    Args:
        element_markers: Per-element domain marker array.
        sicn_values: Per-element SICN quality values.
        gamma_values: Per-element gamma quality values.
        volume_values: Per-element volume values.

    Returns:
        Mapping from marker integer to :class:`MeshQualityReport`.
    """
    families = (
        np.asarray(element_families, dtype=np.str_)
        if element_families is not None
        and len(element_families) == len(element_markers)
        else None
    )
    result: dict[int, MeshQualityReport] = {}
    for marker in np.unique(element_markers):
        mask = element_markers == marker
        s = sicn_values[mask]
        raw_gamma = gamma_values[mask]
        g = raw_gamma[np.isfinite(raw_gamma)]
        v = volume_values[mask]
        if s.size == 0:
            continue
        sicn_hist, _ = np.histogram(s, bins=20, range=(-1.0, 1.0))
        gamma_hist, _ = np.histogram(g, bins=20, range=(0.0, 1.0))
        family_quality = None
        if families is not None:
            family_quality = {
                str(family): _gmsh_quality_family_summary(
                    str(family),
                    sicn_values[mask & (families == family)],
                    gamma_values[mask & (families == family)],
                )
                for family in sorted(str(value) for value in np.unique(families[mask]))
            }
        result[int(marker)] = MeshQualityReport(
            n_elements=int(mask.sum()),
            sicn_min=float(np.min(s)),
            sicn_max=float(np.max(s)),
            sicn_mean=float(np.mean(s)),
            sicn_p5=float(np.percentile(s, 5)),
            sicn_histogram=sicn_hist.tolist(),
            gamma_min=float(np.min(g)) if g.size else 0.0,
            gamma_mean=float(np.mean(g)) if g.size else 0.0,
            gamma_histogram=gamma_hist.tolist(),
            volume_min=float(np.min(v)),
            volume_max=float(np.max(v)),
            volume_mean=float(np.mean(v)),
            volume_std=float(np.std(v)),
            avg_quality=float(np.mean(s)),
            gamma_element_count=int(g.size),
            quality_by_family=family_quality,
        )
    return result


def _gmsh_metric_family_summary(
    values: NDArray[np.float64],
    *,
    metric: str,
) -> dict[str, object]:
    if metric == "sicn":
        lower, upper = -1.0, 1.0
        threshold = SICN_P05_QUALITY_THRESHOLD
        percentile = float(np.percentile(values, 5.0))
    else:
        lower, upper = 0.0, 1.0
        threshold = GAMMA_MIN_QUALITY_THRESHOLD
        percentile = float(np.percentile(values, 5.0))
    histogram, _ = np.histogram(values, bins=20, range=(lower, upper))
    below_threshold = int(np.count_nonzero(values < threshold))
    width = (upper - lower) / 20.0
    return {
        "status": "available",
        "source": "gmsh",
        "min": float(np.min(values)),
        "p05": percentile,
        "mean": float(np.mean(values)),
        "max": float(np.max(values)),
        "threshold": threshold,
        "below_threshold_count": below_threshold,
        "below_threshold_fraction": below_threshold / float(values.size),
        "histogram": [
            {
                "lo": lower + width * index,
                "hi": lower + width * (index + 1),
                "count": int(count),
            }
            for index, count in enumerate(histogram)
        ],
    }


def _gmsh_quality_family_summary(
    family: str,
    sicn_values: NDArray[np.float64],
    gamma_values: NDArray[np.float64],
) -> dict[str, object]:
    sicn = np.asarray(sicn_values, dtype=np.float64)
    gamma = np.asarray(gamma_values, dtype=np.float64)
    row: dict[str, object] = {
        "cell_count": int(sicn.size),
        "source": "gmsh",
        "sicn": (
            _gmsh_metric_family_summary(sicn, metric="sicn")
            if sicn.size
            else {"status": "unavailable", "reason": "No Gmsh SICN samples were returned."}
        ),
    }
    if family in {"tet4", "prism6"}:
        valid_gamma = gamma[np.isfinite(gamma)]
        row["gamma"] = (
            _gmsh_metric_family_summary(valid_gamma, metric="gamma")
            if valid_gamma.size
            else {"status": "unavailable", "reason": "No Gmsh gamma samples were returned."}
        )
    else:
        row["gamma"] = {
            "status": "unavailable",
            "reason": f"Gmsh gamma is not defined for {family}.",
        }
    return row


def _validated_gmsh_quality_channel(
    gmsh: Any,
    all_tags: list[int],
    channel: str,
) -> NDArray[np.float64]:
    """Read one Gmsh quality channel with count/dtype/finite guards."""
    raw = gmsh.model.mesh.getElementQualities(all_tags, channel)
    try:
        values = np.asarray(raw, dtype=np.float64).reshape(-1)
    except (TypeError, ValueError, OverflowError) as exc:
        raise GmshQualityExtractionError(
            channel=channel,
            expected_count=len(all_tags),
            actual_count=None,
            reason=f"quality response is not numeric: {exc}",
        ) from exc
    if values.size != len(all_tags):
        raise GmshQualityExtractionError(
            channel=channel,
            expected_count=len(all_tags),
            actual_count=int(values.size),
        )
    finite = np.isfinite(values)
    if not np.all(finite):
        raise GmshQualityExtractionError(
            channel=channel,
            expected_count=len(all_tags),
            actual_count=int(values.size),
            nonfinite_indices=tuple(int(index) for index in np.flatnonzero(~finite)),
        )
    return values


def _extract_quality_metrics(
    gmsh: Any,
    opts: MeshOptions,
    element_markers: NDArray[np.uint32] | None = None,
) -> tuple[MeshQualityReport, dict[int, MeshQualityReport] | None]:
    """Extract per-element quality metrics from the current Gmsh mesh."""
    emit_progress("Gmsh: extracting quality metrics")

    # Collect all 3D element tags
    elem_types, elem_tags_blocks, _ = gmsh.model.mesh.getElements(dim=3)
    all_tags: list[int] = []
    element_families: list[str] = []
    for element_type, block in zip(elem_types, elem_tags_blocks, strict=True):
        tags = np.asarray(block).reshape(-1)
        try:
            all_tags.extend(int(tag) for tag in tags)
        except (TypeError, ValueError, OverflowError) as exc:
            raise GmshQualityExtractionError(
                channel="element_tags",
                expected_count=int(tags.size),
                actual_count=None,
                reason=f"element tags are not integer-like: {exc}",
            ) from exc
        family = SUPPORTED_VOLUME_ELEMENTS.get(int(element_type), ("unknown", 0))[0]
        element_families.extend([family] * int(tags.size))

    sorted_tags = np.sort(np.asarray(all_tags, dtype=np.uint64))
    repeated = sorted_tags[1:] == sorted_tags[:-1]
    if np.any(repeated):
        duplicate_tags = np.unique(sorted_tags[1:][repeated]).tolist()
        raise GmshQualityExtractionError(
            channel="element_tags",
            expected_count=len(all_tags),
            actual_count=len(all_tags),
            reason=f"duplicate element tags={duplicate_tags[:8]}",
        )

    del sorted_tags, repeated
    if not all_tags:
        return MeshQualityReport(
            n_elements=0,
            sicn_min=0.0, sicn_max=0.0, sicn_mean=0.0, sicn_p5=0.0,
            sicn_histogram=[0] * 20,
            gamma_min=0.0, gamma_mean=0.0,
            gamma_histogram=[0] * 20,
            volume_min=0.0, volume_max=0.0, volume_mean=0.0, volume_std=0.0,
            avg_quality=0.0,
            gamma_element_count=0,
            quality_by_family={},
        ), None

    sicn = _validated_gmsh_quality_channel(gmsh, all_tags, "minSICN")
    family_values = np.asarray(element_families, dtype=np.str_)
    gamma_defined = np.isin(family_values, ("tet4", "prism6"))
    tags_by_index = np.asarray(all_tags, dtype=np.int64)
    gamma = (
        _validated_gmsh_quality_channel(
            gmsh,
            tags_by_index[gamma_defined].tolist(),
            "gamma",
        )
        if np.any(gamma_defined)
        else np.zeros(0, dtype=np.float64)
    )
    gamma_values = np.full(len(all_tags), np.nan, dtype=np.float64)
    gamma_values[gamma_defined] = gamma
    vols = _validated_gmsh_quality_channel(gmsh, all_tags, "volume")
    try:
        avg_q = float(gmsh.option.getNumber("Mesh.AvgQuality"))
    except (TypeError, ValueError, OverflowError) as exc:
        raise GmshQualityExtractionError(
            channel="avg_quality",
            expected_count=1,
            actual_count=None,
            reason=f"Mesh.AvgQuality is not numeric: {exc}",
        ) from exc
    if not np.isfinite(avg_q):
        raise GmshQualityExtractionError(
            channel="avg_quality",
            expected_count=1,
            actual_count=1,
            nonfinite_indices=(0,),
        )
    resolved_markers = (
        np.asarray(element_markers, dtype=np.uint32)
        if element_markers is not None and len(element_markers) == len(all_tags)
        else _extract_element_markers_for_tags(gmsh, all_tags)
    )

    sicn_hist, _ = np.histogram(sicn, bins=20, range=(-1.0, 1.0))
    gamma_hist, _ = np.histogram(gamma, bins=20, range=(0.0, 1.0))
    quality_by_family = {
        str(family): _gmsh_quality_family_summary(
            str(family),
            sicn[family_values == family],
            gamma_values[family_values == family],
        )
        for family in sorted(str(value) for value in np.unique(family_values))
    }

    return MeshQualityReport(
        n_elements=len(all_tags),
        sicn_min=float(np.min(sicn)),
        sicn_max=float(np.max(sicn)),
        sicn_mean=float(np.mean(sicn)),
        sicn_p5=float(np.percentile(sicn, 5)),
        sicn_histogram=sicn_hist.tolist(),
        gamma_min=float(np.min(gamma)) if gamma.size else 0.0,
        gamma_mean=float(np.mean(gamma)) if gamma.size else 0.0,
        gamma_histogram=gamma_hist.tolist(),
        volume_min=float(np.min(vols)),
        volume_max=float(np.max(vols)),
        volume_mean=float(np.mean(vols)),
        volume_std=float(np.std(vols)),
        avg_quality=float(avg_q),
        element_sicn=sicn.tolist() if opts.per_element_quality else None,
        element_gamma=(
            gamma_values.tolist()
            if opts.per_element_quality and np.all(gamma_defined)
            else None
        ),
        element_volume=vols.tolist() if opts.per_element_quality else None,
        element_tags=[int(tag) for tag in all_tags],
        gamma_element_count=int(gamma.size),
        quality_by_family=quality_by_family,
    ), (
        extract_per_domain_quality(
            resolved_markers,
            sicn,
            gamma_values,
            vols,
            family_values,
        )
        if resolved_markers is not None and len(resolved_markers) == len(all_tags)
        else None
    )


def _extract_element_markers_for_tags(
    gmsh: Any,
    all_tags: list[int],
) -> NDArray[np.int32] | None:
    """Return canonical semantic markers aligned to ``all_tags`` order."""
    if not all_tags:
        return np.zeros(0, dtype=np.int32)
    requested = np.asarray(all_tags, dtype=np.uint64)
    order = np.argsort(requested, kind="stable")
    sorted_tags = requested[order]
    repeated = sorted_tags[1:] == sorted_tags[:-1]
    if np.any(repeated):
        raise MeshPhysicalTagCoverageError(
            all_tags=all_tags,
            duplicate_tags={int(tag): (int(tag),) for tag in sorted_tags[1:][repeated]},
        )
    try:
        physical_groups = gmsh.model.getPhysicalGroups(dim=3)
    except Exception:
        return None
    if not physical_groups:
        return None
    # Keep one raw physical ID per requested tag. A dictionary of Python sets
    # per element previously dominated the peak memory of large Tet4 meshes.
    owners = np.full(len(requested), -1, dtype=np.int64)
    result = np.empty(len(requested), dtype=np.uint32)
    duplicates: dict[int, set[int]] = {}
    extras: dict[int, set[int]] = {}
    found = False
    for _dim, phys_tag in physical_groups:
        physical_marker = int(phys_tag)
        try:
            physical_name = gmsh.model.getPhysicalName(3, phys_tag)
        except Exception:
            physical_name = None
        marker = _semantic_marker_from_name(physical_name, physical_marker)
        try:
            entities = gmsh.model.getEntitiesForPhysicalGroup(3, phys_tag)
        except Exception:
            continue
        for entity in entities:
            try:
                _types, tag_blocks, _node_blocks = gmsh.model.mesh.getElements(3, entity)
            except Exception:
                continue
            for block in tag_blocks:
                tags = np.asarray(block, dtype=np.uint64).reshape(-1)
                if not tags.size:
                    continue
                found = True
                idx = np.searchsorted(sorted_tags, tags)
                valid = (idx < len(order)) & (sorted_tags[np.minimum(idx, len(order)-1)] == tags)
                for tag in tags[~valid]:
                    extras.setdefault(int(tag), set()).add(physical_marker)
                target = order[idx[valid]]
                previous = owners[target]
                conflict = (previous != -1) & (previous != physical_marker)
                for pos in target[conflict]:
                    duplicates.setdefault(int(requested[pos]), set()).update((int(owners[pos]), physical_marker))
                owners[target] = physical_marker
                result[target] = marker
    if not found:
        return None
    missing = np.sort(requested[owners == -1])
    duplicates.update((tag, groups) for tag, groups in extras.items() if len(groups) > 1)
    if missing.size or extras or duplicates:
        raise MeshPhysicalTagCoverageError(
            all_tags=all_tags, missing_tags=missing.tolist(), extra_tags=sorted(extras),
            duplicate_tags={tag: tuple(sorted(groups)) for tag, groups in duplicates.items()},
        )
    return result


def _extract_gmsh_typed_connectivity(
    gmsh: Any,
    element_blocks: tuple[list[int], list[np.ndarray], list[np.ndarray]],
    node_index: dict[int, int],
    *,
    dimension: int,
) -> tuple[list[str], NDArray[np.int64], NDArray[np.int32]]:
    element_types, _, node_tags_blocks = element_blocks
    types: list[str] = []
    offsets = [0]
    nodes: list[int] = []
    for element_type, tags in zip(element_types, node_tags_blocks):
        num_nodes, kind = _gmsh_element_properties(
            gmsh,
            int(element_type),
            dimension=dimension,
            supported=(
                SUPPORTED_VOLUME_ELEMENTS
                if dimension == 3
                else SUPPORTED_BOUNDARY_ELEMENTS
            ),
            context=("volume extraction" if dimension == 3 else "boundary extraction"),
        )
        flat = [node_index[int(tag)] for tag in tags]
        if len(flat) % num_nodes != 0:
            raise ValueError(
                f"gmsh connectivity for element type {element_type} has {len(flat)} "
                f"entries, not divisible by {num_nodes}"
            )
        for start in range(0, len(flat), num_nodes):
            types.append(kind)
            nodes.extend(
                _canonical_gmsh_nodes(
                    int(element_type),
                    flat[start : start + num_nodes],
                )
            )
            offsets.append(len(nodes))
    return (
        types,
        np.asarray(offsets, dtype=np.int64),
        np.asarray(nodes, dtype=np.int32),
    )


def _extract_gmsh_connectivity(
    gmsh: Any,
    element_blocks: tuple[list[int], list[np.ndarray], list[np.ndarray]],
    node_index: dict[int, int],
    nodes_per_element: int,
) -> NDArray[np.int32]:
    """Derived legacy fixed-arity view used only by tet4/tri3 callers."""
    dimension = 3 if nodes_per_element == 4 else 2
    expected = "tet4" if dimension == 3 else "tri3"
    types, _offsets, nodes = _extract_gmsh_typed_connectivity(
        gmsh,
        element_blocks,
        node_index,
        dimension=dimension,
    )
    if any(kind != expected for kind in types):
        raise ValueError(
            f"{expected}-only compatibility extraction cannot represent typed mixed connectivity"
        )
    return nodes.reshape((-1, nodes_per_element))


# ---------------------------------------------------------------------------
# Adaptive remeshing with PostView background size field
# ---------------------------------------------------------------------------
