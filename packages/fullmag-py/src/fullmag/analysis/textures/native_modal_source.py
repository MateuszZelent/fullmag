"""Prepare explicitly mapped native FEM modal fields for texture branch tracking.

The caller supplies a trusted mesh binding and a bounded, generation-scoped
member reader (local or CAS). No paths are taken from user job parameters.
Only native Tet4 P1 FMMT v1/v2 and uncompressed native Zarr v2 are qualified.
"""
from __future__ import annotations

import hashlib
import json
import math
from pathlib import Path, PurePosixPath
import re
import struct
from typing import Any, Callable, Mapping, Sequence

import numpy as np

from fullmag.analysis.topological_modes import decode_fmmt_topology

_MAX_MEMBER = 256 * 1024 * 1024
_MAX_SWEEP_BYTES = 256 * 1024 * 1024
_DIGEST = re.compile(r"(?:sha256:)?([0-9a-f]{64})\Z")
_PHASORS = {
    "exp_plus_i_omega_t": 1,
    "exp_i_omega_t": 1,
    "exp_minus_i_omega_t": -1,
}


def _digest(value: Any, label: str) -> str:
    match = _DIGEST.fullmatch(value) if isinstance(value, str) else None
    if not match:
        raise ValueError(f"{label} must be a SHA-256 digest")
    return match.group(1)


def _checked_bytes(raw: bytes, digest: str, label: str) -> bytes:
    if hashlib.sha256(raw).hexdigest() != _digest(digest, label):
        raise ValueError(f"{label} checksum mismatch")
    return raw


def _member(reader: Callable[[str, int], bytes], name: str, limit: int = _MAX_MEMBER) -> bytes:
    if (not isinstance(name, str) or not name or "\\" in name
            or any(ord(c) < 32 for c in name)
            or PurePosixPath(name).is_absolute()
            or any(p in ("", ".", "..") for p in name.split("/"))):
        raise ValueError("Unsafe native modal member path")
    data = reader(name, limit)
    if not isinstance(data, bytes) or len(data) > limit:
        raise ValueError(f"Native modal member exceeds limit: {name}")
    return data


def _json(reader: Callable[[str, int], bytes], name: str) -> dict[str, Any]:
    value = json.loads(_member(reader, name, 1024 * 1024))
    if not isinstance(value, dict):
        raise ValueError(f"Native modal metadata is not an object: {name}")
    return value


def _index(value: Any, label: str) -> int:
    if type(value) is not int or value < 0:
        raise ValueError(f"Invalid {label}")
    return value


def _array_contract(meta: Mapping[str, Any], shape: list[int], chunks: list[int]) -> None:
    if (meta.get("zarr_format") != 2 or meta.get("shape") != shape
            or meta.get("chunks") != chunks or meta.get("dtype") != "<f8"
            or meta.get("compressor") is not None or meta.get("filters") is not None
            or meta.get("order") != "C" or meta.get("dimension_separator", ".") != "."):
        raise ValueError("Unsupported native modal Zarr array layout")


def _geometry(fmmt: bytes, binding: Mapping[str, Any], object_id: str,
              core_node_indices: Mapping[str, Sequence[int]]) -> tuple[int, dict[str, np.ndarray]]:
    # The binding must be supplied by the same verified artifact generation as
    # FMMT and the mode metadata. A topology fingerprint is not an FMMT hash.
    if not isinstance(fmmt, bytes) or len(fmmt) > _MAX_MEMBER:
        raise ValueError("Invalid or excessive FMMT payload")
    _checked_bytes(fmmt, binding.get("fmmt_sha256"), "FMMT")
    if len(fmmt) >= 8 and any(fmmt[6:8]):
        raise ValueError("Invalid FMMT reserved header")
    if len(fmmt) >= 64 and fmmt[4] == 2:
        n, c, f, cc, fc, cm, fm, header, co, fo = struct.unpack_from("<10I", fmmt, 8)
        if header != 64 or any(fmmt[48:64]) or co not in (0, c) or fo not in (0, f):
            raise ValueError("Unsupported FMMT v2 header")
        pos = 64
        sizes = [24*n, 4*c, 4*(c+1), 4*cc, 4*f, 4*f, 4*(f+1), 4*fc, 4*cm, 4*fm]
        if co:
            sizes.append(8*co)
        if fo:
            sizes.append(8*fo)
        for size in sizes:
            aligned = (pos + 7) & ~7
            if aligned > len(fmmt) or any(fmmt[pos:aligned]):
                raise ValueError("Invalid FMMT v2 padding")
            pos = aligned + size
            if pos > len(fmmt):
                raise ValueError("Truncated FMMT v2 section")
        if pos != len(fmmt):
            raise ValueError("Unexpected trailing FMMT v2 data")
    _digest(binding.get("topology_fingerprint"), "mesh topology fingerprint")
    if not isinstance(binding.get("mesh_id"), str) or not binding["mesh_id"]:
        raise ValueError("Missing native mesh identity")
    topo = decode_fmmt_topology(fmmt)  # rejects unsupported versions, including v3
    nodes = topo.positions_m
    count = topo.node_count
    if (not len(topo.cell_types) or np.any(topo.cell_types != 1)
            or not np.array_equal(topo.cell_offsets, np.arange(0, 4 * len(topo.cell_types) + 1, 4))
            or len(topo.cell_nodes) != 4 * len(topo.cell_types)):
        raise ValueError("Native modal geometry requires Tet4 P1 cells")
    cells = topo.cell_nodes.astype(np.int64).reshape(-1, 4)
    if (np.any(np.diff(np.sort(cells, axis=1), axis=1) == 0)
            or len(np.unique(np.sort(cells, axis=1), axis=0)) != len(cells)):
        raise ValueError("Duplicate or degenerate native modal tetrahedra")
    xyz = nodes[cells]
    determinants = np.linalg.det(xyz[:, 1:] - xyz[:, :1])
    if not np.all(np.isfinite(determinants)) or np.any(determinants == 0):
        raise ValueError("Degenerate native modal tetrahedra")
    owners = binding.get("element_object_ids")
    if (not isinstance(owners, (list, tuple)) or len(owners) != len(cells)
            or not all(isinstance(v, str) and v for v in owners)
            or not isinstance(object_id, str) or not object_id):
        raise ValueError("Explicit element ownership is required")
    owners = np.asarray(owners, dtype=object)
    owned = np.zeros(count, dtype=bool)
    foreign = np.zeros(count, dtype=bool)
    owned[cells[owners == object_id].reshape(-1)] = True
    foreign[cells[owners != object_id].reshape(-1)] = True
    if not np.any(owned) or not core_node_indices:
        raise ValueError("Missing magnetic object or selected cores")
    cores: dict[str, np.ndarray] = {}
    seen: set[int] = set()
    for core_id, raw_indices in core_node_indices.items():
        if not isinstance(core_id, str) or not core_id or not raw_indices:
            raise ValueError("Every selected core requires explicit node indices")
        indices = np.asarray([_index(v, "core node index") for v in raw_indices], dtype=np.int64)
        if (np.any(indices >= count) or len(np.unique(indices)) != len(indices)
                or np.any(~owned[indices]) or np.any(foreign[indices])
                or any(int(i) in seen for i in indices)):
            raise ValueError("Core nodes overlap or are outside the selected object")
        indices.sort()
        seen.update(map(int, indices))
        cores[core_id] = indices
    return count, cores


def _mode(reader: Callable[[str, int], bytes], meta: dict[str, Any], *, sample: int,
          raw: int, n: int, binding: Mapping[str, Any], spectrum_revision: str,
          phasor_convention: str) -> tuple[np.ndarray, float, np.ndarray]:
    if (meta.get("schema_version") != "eigen_mode.v2" or meta.get("sample_index") != sample
            or meta.get("raw_mode_index") != raw or meta.get("source_spectrum_revision") != spectrum_revision
            or meta.get("mode_field_id") != f"analysis:eigen:sample-{sample:04}:mode-{raw:04}"):
        raise ValueError("Native mode identity or spectrum revision mismatch")
    identity = meta.get("source_mesh_identity")
    if (not isinstance(identity, dict) or identity.get("mesh_id") != binding["mesh_id"]
            or _digest(identity.get("topology_fingerprint"), "mode topology fingerprint")
               != _digest(binding["topology_fingerprint"], "mesh topology fingerprint")
            or identity.get("indexing") != "full_domain_node_order"
            or identity.get("node_count") != n):
        raise ValueError("Native mode mesh identity or node ordering mismatch")
    if (meta.get("storage_format") != "zarr" or meta.get("value_kind") != "complex_spatial_vector"
            or meta.get("component_basis") != "global_xyz" or meta.get("components") != ["x", "y", "z"]
            or meta.get("zarr_dtype") != "<f8" or meta.get("zarr_shape") != [n, 3, 2]
            or meta.get("zarr_chunk_shape") != [n, 3, 2] or meta.get("zarr_compressor") is not None
            or meta.get("mode_field_sample_count") != n
            or meta.get("payload_encoding") != "f64_interleaved_real_imag_xyz"):
        raise ValueError("Unsupported native modal vector encoding")
    array = f"eigen/mode_fields.zarr/sample_{sample:04}/mode_{raw:04}/vector_xyz_complex"
    if (meta.get("zarr_store_path") != "eigen/mode_fields.zarr"
            or meta.get("zarr_array_path") != array or meta.get("zarr_chunk_path") != array + "/0.0.0"):
        raise ValueError("Native modal Zarr path mismatch")
    store = _json(reader, "eigen/mode_fields.zarr/.zattrs")
    attrs = _json(reader, array + "/.zattrs")
    if (store.get("fullmag_kind") != "frequency_domain_mode_field_store"
            or store.get("storage_layout") != "aos_xyz_complex_pairs"
            or attrs.get("quantity_id") != "delta_m" or attrs.get("value_kind") != "complex_spatial_vector"
            or attrs.get("component_basis") != "global_xyz" or attrs.get("component_order") != ["x", "y", "z"]
            or attrs.get("complex_order") != ["real", "imag"] or attrs.get("axes") != ["spatial_sample", "component", "complex"]
            or attrs.get("sample_index") != sample or attrs.get("raw_mode_index") != raw
            or attrs.get("mode_field_sample_count") != n):
        raise ValueError("Native modal Zarr attributes mismatch")
    _array_contract(_json(reader, array + "/.zarray"), [n, 3, 2], [n, 3, 2])
    payload = _checked_bytes(_member(reader, array + "/0.0.0"), meta.get("payload_sha256"), "mode payload")
    if len(payload) != n * 6 * 8:
        raise ValueError("Native modal vector byte length mismatch")
    vector = np.frombuffer(payload, dtype="<f8").reshape(n, 3, 2).copy()
    if not np.all(np.isfinite(vector)):
        raise ValueError("Non-finite native modal vector")
    native_phasor = meta.get("phasor_convention")
    if native_phasor == "not_applicable_real_reference":
        if np.any(vector[..., 1] != 0):
            raise ValueError("Real-reference mode has imaginary components")
    elif native_phasor in _PHASORS:
        if _PHASORS[native_phasor] != _PHASORS[phasor_convention]:
            vector[..., 1] *= -1
    else:
        raise ValueError("Unknown native modal phasor convention")
    freq = meta.get("frequency_hz")
    if isinstance(freq, bool) or not isinstance(freq, (int, float)) or not math.isfinite(freq) or freq <= 0:
        raise ValueError("Native mode requires a positive finite frequency")
    coeff = meta.get("coefficients")
    if not isinstance(coeff, dict):
        raise ValueError("Native modal mass weights unavailable; export a scientific profile")
    weights_path = "eigen/coefficients.zarr/basis/mass_weights"
    if (coeff.get("mass_weights_zarr_array_path") != weights_path
            or coeff.get("mass_weights_zarr_chunk_path") != weights_path + "/0"
            or coeff.get("mass_weights_shape") != [n] or coeff.get("mass_weights_count") != n):
        raise ValueError("Native modal weight layout mismatch")
    _array_contract(_json(reader, weights_path + "/.zarray"), [n], [n])
    weight_attrs = _json(reader, weights_path + "/.zattrs")
    if weight_attrs.get("quantity_id") != "node_mass_weights" or weight_attrs.get("unit") != "m^3":
        raise ValueError("Native modal weight attributes mismatch")
    raw_weights = _checked_bytes(_member(reader, weights_path + "/0"), coeff.get("mass_weights_sha256"), "mass weights")
    if len(raw_weights) != n * 8:
        raise ValueError("Native modal weight byte length mismatch")
    weights = np.frombuffer(raw_weights, dtype="<f8").copy()
    if not np.all(np.isfinite(weights)) or np.any(weights < 0):
        raise ValueError("Invalid native modal mass weights")
    return vector, float(freq), weights


def prepare_native_mode_sweeps(
    reader: Callable[[str, int], bytes], *, fmmt: bytes, mesh_binding: Mapping[str, Any],
    object_id: str, core_node_indices: Mapping[str, Sequence[int]],
    samples: Sequence[Mapping[str, Any]], phasor_convention: str,
    parameter_name: str, parameter_units: str,
) -> dict[str, dict[str, Any]]:
    """Build one mode_sweep group per explicitly mapped core.

    Each sample requires source_id, physics_sha256, spectrum_revision,
    parameter_value, sample_index and raw_mode_indices. The binding, source IDs
    and physics hashes must come from the caller's verified generation manifest.
    The same mesh and native nodal mass weights are required at every sample.
    """
    if phasor_convention not in ("exp_plus_i_omega_t", "exp_minus_i_omega_t"):
        raise ValueError("Unsupported target phasor convention")
    if (not isinstance(parameter_name, str) or not parameter_name
            or not isinstance(parameter_units, str) or not parameter_units
            or not isinstance(samples, (list, tuple)) or not 1 <= len(samples) <= 64):
        raise ValueError("A physical sweep parameter and samples are required")
    n, cores = _geometry(fmmt, mesh_binding, object_id, core_node_indices)
    source_ids, physics, params, raw_indices, frequencies, vectors = [], [], [], [], [], []
    weights = None
    for sample in samples:
        sid = sample.get("source_id")
        if not isinstance(sid, str) or not sid or sid in source_ids:
            raise ValueError("Sweep source IDs must be unique")
        source_ids.append(sid)
        physics.append(_digest(sample.get("physics_sha256"), "source physics hash"))
        p = sample.get("parameter_value")
        if isinstance(p, bool) or not isinstance(p, (int, float)) or not math.isfinite(p):
            raise ValueError("Invalid physical sweep parameter")
        params.append(float(p))
        si = _index(sample.get("sample_index"), "sample index")
        modes = sample.get("raw_mode_indices")
        if not isinstance(modes, (list, tuple)) or not modes:
            raise ValueError("Explicit selected raw mode indices are required")
        ri = [_index(v, "raw mode index") for v in modes]
        if len(ri) > 16 or n * 48 * len(ri) * len(samples) > _MAX_SWEEP_BYTES:
            raise ValueError("Native modal sweep exceeds preparation limit")
        if len(set(ri)) != len(ri):
            raise ValueError("Duplicate raw mode indices")
        if raw_indices and len(ri) != len(raw_indices[0]):
            raise ValueError("The number of selected modes must be constant")
        revision = sample.get("spectrum_revision")
        if not isinstance(revision, str) or not revision:
            raise ValueError("Verified source spectrum revision is required")
        row, hz = [], []
        for raw in ri:
            meta = _json(reader, f"eigen/modes/sample_{si:04}/mode_{raw:04}.json")
            vec, freq, current_weights = _mode(reader, meta, sample=si, raw=raw, n=n,
                binding=mesh_binding, spectrum_revision=revision, phasor_convention=phasor_convention)
            if weights is None:
                weights = current_weights
            elif not np.array_equal(weights, current_weights):
                raise ValueError("Native mass weights change across the sweep")
            row.append(vec)
            hz.append(freq)
        raw_indices.append(ri)
        frequencies.append(hz)
        vectors.append(row)
    if len(params) > 1 and np.any(np.diff(params) <= 0):
        raise ValueError("Sweep parameter must increase strictly")
    full_vectors = np.asarray(vectors, dtype=np.float64)  # S,M,N,3,2
    assert weights is not None
    groups = {}
    for core_id, indices in cores.items():
        if np.any(weights[indices] <= 0):
            raise ValueError("Selected core contains nodes without positive native mass weights")
        groups[core_id] = {
            "attrs": {"schema": "fullmag.mode_sweep.v1", "source_kind": "modal_eigen",
                      "mesh_id": mesh_binding["mesh_id"], "parameter_name": parameter_name,
                      "parameter_units": parameter_units, "source_ids": source_ids,
                      "physics_sha256": physics, "phasor_convention": phasor_convention,
                      "object_id": object_id, "core_id": core_id,
                      "source_node_indices": indices.tolist()},
            "arrays": {"parameter_values": np.asarray(params, dtype="<f8"),
                       "frequencies_hz": np.asarray(frequencies, dtype="<f8"),
                       "raw_indices": np.asarray(raw_indices, dtype="<i8"),
                       "mode_vectors_ri": full_vectors[:, :, indices, :, :].astype("<f8", copy=False),
                       "weights": weights[indices].astype("<f8", copy=False)},
        }
    return groups


def write_mode_sweep_zarr(destination: Path, group: Mapping[str, Any]) -> None:
    """Write a new uncompressed Zarr v2 store. Existing destinations are refused."""
    destination = Path(destination)
    arrays = {}
    for name in ("parameter_values", "frequencies_hz", "raw_indices", "mode_vectors_ri", "weights"):
        array = np.ascontiguousarray(group["arrays"][name])
        if array.dtype.str not in ("<f8", "<i8") or not array.size or not np.all(np.isfinite(array)):
            raise ValueError("Invalid prepared mode sweep array")
        arrays[name] = array
    attrs = json.dumps(group["attrs"], allow_nan=False)
    destination.mkdir(parents=False, exist_ok=False)
    (destination / ".zgroup").write_text(json.dumps({"zarr_format": 2}))
    root = destination / "mode_sweep"
    root.mkdir()
    (root / ".zgroup").write_text(json.dumps({"zarr_format": 2}))
    (root / ".zattrs").write_text(attrs)
    for name in ("parameter_values", "frequencies_hz", "raw_indices", "mode_vectors_ri", "weights"):
        array = arrays[name]
        path = root / name
        path.mkdir()
        shape = list(array.shape)
        (path / ".zarray").write_text(json.dumps({"zarr_format": 2, "shape": shape, "chunks": shape,
            "dtype": array.dtype.str, "compressor": None, "fill_value": 0, "order": "C",
            "filters": None, "dimension_separator": "."}))
        (path / ".".join("0" for _ in shape)).write_bytes(array.tobytes(order="C"))
