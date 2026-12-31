"""Owner-bound access to native modal generations and texture branch analysis.

The host must authorize the run and resolve/validate the Rust modal manifest
before constructing a capability. A manifest and expected owner supplied by an
untrusted HTTP request are not an authorization mechanism. The object reader is
a host capability, never a path supplied in analysis parameters.
"""
from __future__ import annotations

import hashlib
import json
import math
import os
from pathlib import Path
import re
import stat
import tempfile
from types import MappingProxyType
from typing import Any, Callable, Mapping

from .native_modal_source import prepare_native_mode_sweeps, write_mode_sweep_zarr

_HEX = re.compile(r"[0-9a-f]{64}\Z")
_MAX_BYTES = 256 * 1024 * 1024
_OWNER_KEYS = ("session_id", "run_id", "step_id", "stage_kind", "task_id",
               "attempt_id", "ownership_epoch", "runtime_id")


def _safe_id(value: Any) -> bool:
    return (isinstance(value, str) and bool(value) and value == value.strip()
            and not any(ord(c) < 32 or ord(c) == 127 for c in value)
            and value not in ("current", "run:current") and not value.endswith(":current"))


def _member_name(value: Any) -> str:
    if (not isinstance(value, str) or not value or len(value.encode("utf-8")) > 1024
            or any(c in value for c in ("\\", ":")) or any(ord(c) < 32 for c in value)
            or any(p in ("", ".", "..") for p in value.split("/"))):
        raise ValueError("Invalid modal generation member path")
    return value


def _hash(value: Any) -> str:
    if not isinstance(value, str) or not _HEX.fullmatch(value):
        raise ValueError("Invalid modal object digest")
    return value


def _owner(value: Mapping[str, Any]) -> dict[str, Any]:
    if not isinstance(value, Mapping) or set(value) != set(_OWNER_KEYS):
        raise ValueError("Explicit complete modal owner is required")
    result = {key: value[key] for key in _OWNER_KEYS}
    if (not all(_safe_id(result[k]) for k in _OWNER_KEYS if k != "ownership_epoch")
            or type(result["ownership_epoch"]) is not int or result["ownership_epoch"] <= 0
            or result["stage_kind"] not in ("eigenmodes", "flat_eigenmodes")):
        raise ValueError("Invalid modal owner")
    return result


def _vector3(value: Any, label: str) -> list[float]:
    if (not isinstance(value, (list, tuple)) or len(value) != 3
            or any(isinstance(v, bool) or not isinstance(v, (int, float))
                   or not math.isfinite(v) for v in value)):
        raise ValueError(f"{label} must contain three finite numbers")
    return [float(v) for v in value]


class AuthorizedModalGeneration:
    """A read-only capability over a host-authorized native modal manifest.

    `manifest` must be the validated output of the host's modal resolver and
    `expected_owner` must come from the authorization decision. Both are
    checked here again. `read_object` accepts a raw SHA-256 and a byte limit.
    """
    def __init__(self, *, manifest: Mapping[str, Any], expected_owner: Mapping[str, Any],
                 read_object: Callable[[str, int], bytes]):
        owner = _owner(expected_owner)
        if not isinstance(manifest, Mapping) or _owner(manifest.get("owner")) != owner:
            raise PermissionError("Modal generation belongs to a different owner")
        if manifest.get("schema_version") != "fullmag.study.modal_eigen_manifest.v2":
            raise ValueError("Unsupported modal manifest schema")
        if not callable(read_object):
            raise PermissionError("Authorized modal object reader is required")
        commit = manifest.get("commit")
        if not isinstance(commit, Mapping) or not isinstance(commit.get("content"), Mapping):
            raise ValueError("Missing modal generation commit")
        content = commit["content"]
        producer = {"run_id": owner["run_id"], "stage_id": owner["step_id"],
                    "stage_kind": owner["stage_kind"]}
        if (content.get("schema_version") != "frequency_domain_artifact_generation.v2"
                or content.get("producer") != producer):
            raise PermissionError("Modal commit producer differs from owner")
        members, committed = manifest.get("members"), content.get("members")
        if (not isinstance(members, Mapping) or not 1 <= len(members) <= 65536
                or not isinstance(committed, Mapping) or set(members) != set(committed)
                or manifest.get("member_count") != len(members)):
            raise ValueError("Modal generation member closure mismatch")
        if not {"frequency_domain/manifest.v1.json", "eigen/diagnostics/solver.v1.json"} <= set(members):
            raise ValueError("Missing native modal control members")
        canonical_members, lookup, refs, portable = {}, {}, {}, set()
        for path in sorted(members):
            _member_name(path)
            if path.lower() in portable:
                raise ValueError("Duplicate portable modal member path")
            portable.add(path.lower())
            entry, record = members[path], committed[path]
            if not isinstance(entry, Mapping) or not isinstance(record, Mapping):
                raise ValueError("Invalid modal member record")
            digest, length = _hash(entry.get("object_ref")), entry.get("byte_length")
            if (type(length) is not int or length < 0 or record.get("byte_length") != length
                    or record.get("sha256") != "sha256:" + digest):
                raise ValueError("Modal member differs from commit")
            if digest in refs and refs[digest] != length:
                raise ValueError("Inconsistent modal object length")
            refs[digest] = length
            canonical_members[path] = {"byte_length": length, "sha256": "sha256:" + digest}
            lookup[path] = (digest, length)
        # Match the field order of the native Rust CommitBody and CommitMember.
        body = {"schema_version": "frequency_domain_artifact_generation.v2",
                "producer": producer, "members": canonical_members}
        raw = json.dumps(body, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode("utf-8")
        generation_id = "sha256:" + hashlib.sha256(raw).hexdigest()
        if manifest.get("generation_id") != generation_id or commit.get("generation_id") != generation_id:
            raise ValueError("Modal generation digest mismatch")
        if (manifest.get("logical_bytes") != sum(length for _, length in lookup.values())
                or manifest.get("unique_cas_bytes") != sum(refs.values())):
            raise ValueError("Modal generation byte totals mismatch")
        self.generation_id = generation_id
        self.owner = MappingProxyType(owner)
        self._members = MappingProxyType(lookup)
        self._read_object = read_object

    def read_member(self, path: str, max_bytes: int) -> bytes:
        path = _member_name(path)
        if type(max_bytes) is not int or not 0 <= max_bytes <= _MAX_BYTES:
            raise ValueError("Invalid modal read limit")
        entry = self._members.get(path)
        if entry is None:
            raise FileNotFoundError(f"Member is not in the authorized generation: {path}")
        digest, length = entry
        if length > max_bytes:
            raise ValueError("Modal member exceeds read limit")
        raw = self._read_object(digest, length)
        if (not isinstance(raw, bytes) or len(raw) != length
                or hashlib.sha256(raw).hexdigest() != digest):
            raise ValueError("Modal object checksum or length mismatch")
        return raw


class LocalModalCasReader:
    """Bounded, no-symlink reader for a host-selected Fullmag session-store root.

    The root is chosen by the trusted host. The open directory descriptor pins
    the selected store. Platforms without descriptor-relative no-follow opens
    are refused.
    """
    def __init__(self, session_store_root: Path):
        if (os.open not in os.supports_dir_fd or not hasattr(os, "O_NOFOLLOW")
                or not hasattr(os, "O_DIRECTORY")):
            raise OSError("Secure descriptor-relative CAS reads are unavailable")
        flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
        root = os.open(session_store_root, flags)
        try:
            objects = os.open("objects", flags, dir_fd=root)
            try:
                self._fd = os.open("sha256", flags, dir_fd=objects)
            finally:
                os.close(objects)
        finally:
            os.close(root)

    def close(self) -> None:
        if self._fd is not None:
            os.close(self._fd)
            self._fd = None

    def __enter__(self) -> LocalModalCasReader:
        return self

    def __exit__(self, *exc: Any) -> None:
        self.close()

    def __call__(self, digest: str, length: int) -> bytes:
        digest = _hash(digest)
        if self._fd is None or type(length) is not int or not 0 <= length <= _MAX_BYTES:
            raise ValueError("Invalid modal CAS read")
        fd = os.open(digest, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=self._fd)
        try:
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode) or info.st_size != length:
                raise ValueError("Modal CAS object is not a regular file of expected length")
            chunks, remaining = [], length
            while remaining:
                chunk = os.read(fd, min(remaining, 1024 * 1024))
                if not chunk:
                    raise ValueError("Truncated modal CAS object")
                chunks.append(chunk)
                remaining -= len(chunk)
            if os.read(fd, 1):
                raise ValueError("Modal CAS object grew during read")
            return b"".join(chunks)
        finally:
            os.close(fd)


def analyze_native_branch_tracking(
    generation: AuthorizedModalGeneration, *, fmmt: bytes, mesh_binding: Mapping[str, Any],
    object_id: str, core_node_indices: Mapping[str, Any], selections: list[Mapping[str, Any]],
    phasor_convention: str, bias_axis: list[float],
) -> dict[str, dict[str, Any]]:
    """Run branch diagnostics for each explicit core using one authorized generation.

    The mesh binding and physics hashes must come from trusted scientific
    provenance. Bias values and the spectrum revision are read from the native
    spectrum. Only a collinear, signed bias-field sweep is supported.
    """
    from .domain_diagnostics import branch_diagnostics

    if not isinstance(generation, AuthorizedModalGeneration):
        raise PermissionError("Authorized modal generation capability is required")
    if not isinstance(selections, list) or not 3 <= len(selections) <= 64:
        raise ValueError("Branch analysis requires 3 to 64 sweep selections")
    if not isinstance(mesh_binding, Mapping):
        raise ValueError("Trusted mesh binding is required")
    if (mesh_binding.get("session_id") != generation.owner["session_id"]
            or mesh_binding.get("run_id") != generation.owner["run_id"]):
        raise PermissionError("Mesh binding belongs to a different run")
    _hash(mesh_binding.get("mesh_generation_sha256"))
    axis = _vector3(bias_axis, "bias axis")
    norm = math.hypot(*axis)
    if not math.isfinite(norm) or norm <= 0:
        raise ValueError("Bias axis must be nonzero")
    axis = [x / norm for x in axis]
    spectrum_bytes = generation.read_member("eigen/spectrum.v2.json", 16 * 1024 * 1024)
    spectrum = json.loads(spectrum_bytes)
    if spectrum.get("schema_version") != "eigen_spectrum.v2":
        raise ValueError("Unsupported native spectrum schema")
    revision = "sha256:" + hashlib.sha256(spectrum_bytes).hexdigest()
    native_samples = {}
    for sample in spectrum.get("samples", []):
        index = sample.get("sample_index")
        if type(index) is not int or index < 0 or index in native_samples:
            raise ValueError("Invalid native spectrum sample identity")
        if (sample.get("mesh_id") != mesh_binding.get("mesh_id")
                or sample.get("topology_revision") != mesh_binding.get("spectrum_topology_revision")
                or not _safe_id(sample.get("topology_revision"))):
            raise ValueError("Native spectrum mesh identity differs from binding")
        native_samples[index] = sample
    samples = []
    for selection in selections:
        if not isinstance(selection, Mapping):
            raise ValueError("Invalid native sweep selection")
        index = selection.get("sample_index")
        if type(index) is not int or index not in native_samples:
            raise ValueError("Selected sample is absent from authorized spectrum")
        modes = selection.get("raw_mode_indices")
        sample = native_samples[index]
        native_modes = sample.get("modes")
        if not isinstance(native_modes, list) or not all(isinstance(m, dict) for m in native_modes):
            raise ValueError("Invalid native spectrum modes")
        available = {}
        for mode in native_modes:
            raw = mode.get("raw_mode_index")
            if type(raw) is not int or raw < 0 or raw in available:
                raise ValueError("Invalid native spectrum mode identity")
            available[raw] = mode
        if (not isinstance(modes, list) or len(modes) < 2
                or any(type(m) is not int or m < 0 or m not in available
                       or available[m].get("mode_field_available") is not True for m in modes)
                or len(set(modes)) != len(modes)):
            raise ValueError("Selected modes are absent from authorized spectrum")
        for raw in modes:
            mode = available[raw]
            path = f"eigen/modes/sample_{index:04}/mode_{raw:04}.json"
            metadata = json.loads(generation.read_member(path, 1024 * 1024))
            if (mode.get("mode_field_id") != f"analysis:eigen:sample-{index:04}:mode-{raw:04}"
                    or mode.get("frequency_hz") != metadata.get("frequency_hz")):
                raise ValueError("Native spectrum and mode metadata disagree")
        field = _vector3(sample.get("external_field_a_per_m"), "native bias field")
        value = sum(a*b for a, b in zip(axis, field))
        residual = math.hypot(*(f-value*a for f, a in zip(field, axis)))
        if not math.isfinite(value) or not math.isfinite(residual):
            raise ValueError("Native bias projection is non-finite")
        if residual > max(1e-12, 1e-10 * math.hypot(*field)):
            raise ValueError("Native bias fields must be collinear with the requested axis")
        samples.append({"sample_index": index, "raw_mode_indices": modes,
                        "source_id": f"{generation.generation_id}:sample-{index}",
                        "physics_sha256": _hash(selection.get("physics_sha256")),
                        "parameter_value": value,
                        "spectrum_revision": revision})
    groups = prepare_native_mode_sweeps(generation.read_member, fmmt=fmmt, mesh_binding=mesh_binding,
        object_id=object_id, core_node_indices=core_node_indices, samples=samples,
        phasor_convention=phasor_convention, parameter_name="bias_field",
        parameter_units="A/m")
    results = {}
    with tempfile.TemporaryDirectory(prefix="fullmag-modal-sweep-") as tmp:
        for index, (core_id, group) in enumerate(groups.items()):
            # Never use a core identifier as a filesystem path.
            path = Path(tmp) / f"core-{index}.zarr"
            write_mode_sweep_zarr(path, group)
            result = {"summary": {}, "raw_blocks": []}
            branch_diagnostics(result, {"reference_path": str(path)},
                               {"branch_tracking": {"use_reference": True}}, phasor_convention)
            results[core_id] = result
    return results
