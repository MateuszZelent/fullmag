"""Read the solver's stage-local Tet4 P1 mesh and nodal Zarr magnetization.

The sidecar is written by fullmag-runner's autosave_zarr. Its mesh ownership
must be explicit. A Cartesian grid is never inferred from node coordinates.
"""
from __future__ import annotations

from dataclasses import replace
import hashlib
import json
from pathlib import Path
from typing import Any
from zipfile import ZipFile

import numpy as np

from .models import TextureFrameV1, TextureSourceV1, canonical_sha256, deterministic_id
from .support import build_fem_support_triangulation, cut_fem_p1_plane


def _mesh_member(store: Path, dataset_path: str) -> dict[str, Any] | None:
    parts = dataset_path.strip("/").split("/")
    if ".." in parts:
        raise ValueError("Unsafe FEM mesh path")
    member = "fem_mesh.json"
    if "stages" in parts:
        i = parts.index("stages")
        if len(parts) > i + 1 and (i == 0 or parts[i - 1] == "main.zarr"):
            member = "/".join([*parts[:i + 2], member])
    if store.is_dir():
        path = store / member
        if not path.is_file():
            return None
        raw = path.read_bytes()
    elif store.is_file() and store.name.lower().endswith(".zip"):
        with ZipFile(store) as archive:
            entries = [info for info in archive.infolist() if info.filename == member]
            if not entries:
                return None
            if len(entries) != 1:
                raise ValueError(f"Ambiguous FEM mesh sidecar {member!r}")
            raw = archive.read(entries[0])
    else:
        return None
    mesh = json.loads(raw)
    if not isinstance(mesh, dict):
        raise ValueError("Invalid native FEM mesh sidecar")
    return mesh


def _integer(value: Any, label: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise ValueError(f"Invalid native FEM {label}")
    return value


def _tet4_mesh(mesh: dict[str, Any]) -> tuple[np.ndarray, np.ndarray]:
    if mesh.get("quadratic_geometry") is not None:
        raise ValueError("Native FEM quadratic geometry is not qualified for Tet4 P1")
    nodes = np.asarray(mesh.get("nodes"), dtype=np.float64)
    if nodes.ndim != 2 or nodes.shape[1] != 3 or not len(nodes) or not np.all(np.isfinite(nodes)):
        raise ValueError("Native FEM mesh requires finite nodes in metres")
    cells = mesh.get("cells")
    if cells is not None:
        if "elements" in mesh:
            raise ValueError("Native FEM mesh has both CSR and legacy topology")
        if not isinstance(cells, dict):
            raise ValueError("Invalid native FEM CSR cells")
        types = cells.get("types", [])
        offsets = cells.get("offsets", [])
        flat = cells.get("nodes", [])
        ordinals = cells.get("global_ordinals", [])
        if (not types or any(t != "tet4" for t in types)
                or len(offsets) != len(types) + 1 or offsets != list(range(0, 4 * len(types) + 1, 4))
                or len(flat) != 4 * len(types)
                or ordinals and (len(ordinals) != len(types) or len(set(ordinals)) != len(ordinals))):
            raise ValueError("Native FEM analysis requires valid Tet4 CSR connectivity")
        raw = flat
    else:
        # Legacy FemMeshPayload stores a rectangular elements array.
        raw = mesh.get("elements")
    array = np.asarray(raw)
    if array.dtype.kind not in "iu" or not array.size or array.size % 4:
        raise ValueError("Native FEM elements must contain integer Tet4 node indices")
    if cells is None and (array.ndim != 2 or array.shape[1] != 4):
        raise ValueError("Native FEM legacy elements must have shape (N, 4)")
    tets = array.astype(np.int64).reshape(-1, 4)
    if np.any(tets < 0) or np.any(tets >= len(nodes)) or np.any(np.diff(np.sort(tets, axis=1), axis=1) == 0):
        raise ValueError("Native FEM Tet4 connectivity references invalid nodes")
    if len(np.unique(np.sort(tets, axis=1), axis=0)) != len(tets):
        raise ValueError("Native FEM mesh contains duplicate tetrahedra")
    xyz = nodes[tets]
    det = np.linalg.det(xyz[:, 1:] - xyz[:, :1])
    if not np.all(np.isfinite(det)) or np.any(det == 0):
        raise ValueError("Native FEM mesh contains degenerate tetrahedra")
    return nodes, tets


def _owned_elements(mesh: dict[str, Any], count: int, requested: str | None) -> tuple[str, np.ndarray]:
    segments = mesh.get("object_segments") or []
    parts = mesh.get("mesh_parts") or []
    magnetic_parts = [p for p in parts if p.get("role") == "magnetic_object" and p.get("object_id")]
    magnetic_ids = {p["object_id"] for p in magnetic_parts}
    if segments:
        ids = np.full(count, None, dtype=object)
        for seg in segments:
            owner = seg.get("object_id")
            if not isinstance(owner, str) or not owner:
                raise ValueError("Native FEM segment requires an object_id")
            start = _integer(seg.get("element_start"), "element_start")
            size = _integer(seg.get("element_count"), "element_count")
            if start + size > count or np.any(ids[start:start + size] != None):  # noqa: E711
                raise ValueError("Native FEM object segments overlap or exceed the mesh")
            ids[start:start + size] = owner
        available = {x for x in ids if x is not None and x != "__air__"}
        if magnetic_ids:
            available &= magnetic_ids
    elif len(magnetic_ids) == 1:
        # The serialized part drops the original marker-set selector. A single
        # magnetic object can be selected using the solver's normalized mask.
        markers = mesh.get("element_markers") or []
        if len(markers) != count or not all(type(v) is int and v in (0, 1) for v in markers):
            raise ValueError("Native FEM mesh lacks an explicit magnetic element mask")
        available = magnetic_ids
        ids = np.full(count, None, dtype=object)
        ids[np.asarray(markers) != 0] = next(iter(available))
    else:
        raise ValueError("Native FEM mesh lacks unambiguous object ownership; explicit object segments are required")
    if requested is None:
        if len(available) != 1:
            raise ValueError("Multiple native FEM magnetic objects; select object_id")
        requested = next(iter(available))
    if requested not in available or not np.any(ids == requested):
        raise ValueError(f"Native FEM magnetic object {requested!r} is missing")
    return requested, ids


def open_native_fem_zarr(
    *, store: Path, dataset_path: str, array_attrs: dict[str, Any], store_attrs: dict[str, Any],
    shape: tuple[int, ...], source_kind: str, stage_id: str | None,
    plane: str, slice_coordinate_m: float | None, object_id: str | None,
    orientation_sign: int, periodic_axes: tuple[bool, bool] | None,
    period_vectors_uv_m: tuple, roi_bounds_uv_m: tuple | None, time_kind: Any,
    read_array: Any, digest: str, times: list, resolved_time_kind: Any,
    manifest_meta: dict[str, Any],
) -> Any:
    """Construct a stream using native sidecar geometry and explicit nodal layout."""
    from .sources import (TextureFrameStream, _execution_content_hash, _live_array_sha256,
                          _open_zarr_root_and_closer)

    mesh = _mesh_member(store, dataset_path)
    if mesh is None:
        raise ValueError("Native FEM trajectory requires its stage-local fem_mesh.json sidecar")
    if array_attrs.get("location") != "node" or array_attrs.get("scope") != "full":
        raise ValueError("Native FEM trajectory requires a full nodal field")
    if array_attrs.get("component_count") != 3 or array_attrs.get("component_order") not in ("xyz", ["x", "y", "z"]):
        raise ValueError("Native FEM magnetization requires xyz components")
    if len(shape) != 2 or shape[1] % 3:
        raise ValueError("Native FEM magnetization requires [sample, 3 * node] layout")
    nodes, tets = _tet4_mesh(mesh)
    if shape[1] != 3 * len(nodes):
        raise ValueError("Native FEM field width does not match the mesh node count")
    owner, ids = _owned_elements(mesh, len(tets), object_id)
    if periodic_axes is None:
        declared_axes = array_attrs.get("periodic_axes", store_attrs.get("periodic_axes"))
        if declared_axes is not None:
            periodic_axes = tuple(declared_axes)
        elif mesh.get("periodic_node_pairs") or mesh.get("periodic_boundary_pairs"):
            raise ValueError("Native FEM periodic mesh requires explicit periodic_axes and period vectors")
        else:
            periodic_axes = (False, False)
    if (len(periodic_axes) != 2 or not all(isinstance(v, bool) for v in periodic_axes)
            or len(period_vectors_uv_m) != 2
            or any(periodic_axes[i] and period_vectors_uv_m[i] is None for i in range(2))):
        raise ValueError("Native FEM periodic axes require explicit physical period vectors")
    if roi_bounds_uv_m is not None:
        bounds = np.asarray(roi_bounds_uv_m, dtype=float)
        if (bounds.shape != (4,) or not np.all(np.isfinite(bounds))
                or bounds[0] >= bounds[1] or bounds[2] >= bounds[3]):
            raise ValueError("Invalid native FEM ROI bounds")
    mesh_hash = canonical_sha256(mesh)
    src = TextureSourceV1.create_standalone(
        source_kind=source_kind, label=store.name,
        content_hash=_execution_content_hash(canonical_sha256(digest, mesh_hash), manifest_meta),
        stage_id=stage_id, dataset_id=dataset_path, path=str(store),
        run_id=next((x for x in (store.name, *dataset_path.split("/")) if x.startswith("run-live-")), None),
        manifest_meta={**manifest_meta, "discretization": "fem", "mesh_sha256": mesh_hash},
    )
    src = replace(src, source_id=deterministic_id("src", source_kind, str(store), dataset_path, stage_id, mesh_hash))

    def cut(values: np.ndarray, index: int):
        section = cut_fem_p1_plane(
            nodes_xyz_m=nodes, elements=tets, nodal_magnetization=values,
            element_object_ids=ids, object_id=owner, plane=plane,
            slice_coordinate_m=slice_coordinate_m, orientation_sign=orientation_sign,
            source_id=src.source_id, sequence=index, source_time_s=times[index],
            time_kind=resolved_time_kind, mesh_revision=mesh_hash,
        )
        support = replace(section.support, periodic_axes=periodic_axes,
                          period_vectors_uv_m=period_vectors_uv_m, roi_bounds_uv_m=roi_bounds_uv_m)
        if any(periodic_axes):
            build_fem_support_triangulation(support, section.frame.magnetization)
        return support, section.frame

    first = cut(read_array, 0)
    support = first[0]

    def frames():
        if canonical_sha256(_mesh_member(store, dataset_path)) != mesh_hash:
            raise ValueError("FEM mesh changed while reading; refusing stale content")
        root, close, _ = _open_zarr_root_and_closer(store)
        try:
            target = root[dataset_path] if dataset_path else root
            from fullmag.init.zarr_layouts import read_structured_zarr_state
            streamed_digest = hashlib.sha256()
            for index in range(shape[0]):
                values = np.asarray(read_structured_zarr_state(
                    target, array_attrs=array_attrs, store_attrs=store_attrs,
                    sample=index, label=dataset_path,
                ).values, dtype=np.float64)
                streamed_digest.update(_live_array_sha256(values).encode("ascii"))
                current_support, section_frame = cut(values, index)
                yield TextureFrameV1.build(
                    sequence=index, magnetization=section_frame.magnetization, support=current_support,
                    source_id=src.source_id, source_step=index, source_time_s=times[index],
                    time_kind=resolved_time_kind, storage_index=index, mesh_revision=mesh_hash,
                    quality=section_frame.quality, reason_codes=section_frame.reason_codes,
                )
            if streamed_digest.hexdigest() != digest:
                raise ValueError("FEM source changed while reading; refusing stale content")
        finally:
            close()

    return TextureFrameStream(source=src, support=support, frame_count=shape[0], _factory=frames)
