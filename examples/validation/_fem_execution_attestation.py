"""Validate requested FEM lane and per-call native GPU attestations."""

from __future__ import annotations

import json
import math
import re
from pathlib import Path
from typing import Any


_SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
_DEVICE_UUID_RE = re.compile(r"^[0-9a-f]{32}$")


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def require_orbit_point_identity(
    store: Path, provenance: dict[str, Any], index: int, *, target: str, phase_count: int
) -> None:
    """Bind the saved array to the stage and branch as seen by the point callback."""
    # The complete GPU execution receipt is published after all point callbacks.
    expected = provenance
    if provenance.get("resolved_device") == "gpu":
        expected = {key: value for key, value in provenance.items() if key != "execution"}
    # Plain Python equality conflates booleans, integers, and loose float equivalents.
    canonical = json.dumps(expected, sort_keys=True, allow_nan=False)

    def matches(meta: dict[str, Any]) -> bool:
        return (
            meta.get("schema_version") == "fullmag.stage_autosave.v1"
            and meta.get("target") == target
            and "execution" not in meta
            and json.dumps(meta.get("provenance"), sort_keys=True, allow_nan=False) == canonical
        )

    attrs = json.loads((store / ".zattrs").read_bytes())
    _require(matches(attrs), "branch attributes disagree with point provenance")
    stage = store / "stages" / f"stage_{index:04d}_orbit"
    meta = json.loads((stage / "manifest.json").read_bytes())
    _require(
        matches(meta)
        and type(meta.get("stage_index")) is int
        and meta["stage_index"] == index
        and meta.get("complete") is True
        and meta.get("stage_id") == "orbit"
        and type(meta.get("field_sample_count")) is int
        and meta["field_sample_count"] == phase_count,
        "point has no complete stage with matching provenance",
    )


def _require_point_publication(
    execution: dict[str, Any], executor: str, expected_point_count: int | None
) -> None:
    """Time one completed branch, never one Hill spectrum or the sum of its rows."""
    autonomous = executor == "mfem_cuda_autonomous_orbit_hbm_v1"
    if not autonomous and "host_point_publication" not in execution:
        # Driven GPU branches predate the optional callback timer.
        return
    record = execution.get("host_point_publication")
    _require(
        (autonomous or executor == "mfem_cuda_driven_orbit_hbm_v1")
        and isinstance(record, dict),
        "missing or unexpected GPU branch publication record",
    )
    count = record.get("point_count")
    elapsed = record.get("wall_seconds")
    _require(
        type(count) is int and type(expected_point_count) is int
        and count == expected_point_count > 0,
        "GPU publication count differs from the completed branch",
    )
    _require(
        type(elapsed) in (int, float)
        and 0.0 <= elapsed <= execution["receipt"]["total_seconds"],
        "GPU publication time is outside the native call",
    )


def require_fem_execution(
    payload: dict[str, Any],
    *,
    expected_backend: str = "fem",
    expected_device: str = "cpu",
    expected_executor: str | None = None,
    expected_linear_solver: str | None = None,
    expected_linear_solver_execution: str | None = None,
    expected_host_solver_fallback: bool | None = None,
    minimum_linear_solve_count: int = 0,
    expected_point_count: int | None = None,
) -> None:
    """Check legacy CPU fields or a complete, per-call strict GPU receipt.

    ``payload`` may be an artifact manifest or orbit provenance object.
    Existing CPU artifacts predate nested execution receipts, so their original
    resolved backend/device/precision checks remain the default contract.
    """
    _require(expected_backend == "fem", "this checker supports FEM artifacts only")
    _require(expected_device in {"cpu", "gpu"}, "expected device must be cpu or gpu")
    requested_device = payload.get("requested_device")
    if requested_device is not None:
        _require(requested_device == expected_device, "requested device differs from the expected device")

    execution = payload.get("execution")
    if expected_device == "cpu":
        _require(payload.get("resolved_backend") == expected_backend, "result is not FEM")
        _require(payload.get("resolved_device") == "cpu", "resolved device differs from expected device CPU")
        _require(payload.get("resolved_precision") == "double", "result is not FP64")
        if execution is not None:
            _require(isinstance(execution, dict), "CPU execution attestation is malformed")
            _require("host_point_publication" not in execution, "unexpected CPU publication record")
            requested = execution.get("requested_execution")
            resolved = execution.get("resolved_execution")
            _require(
                isinstance(requested, dict) and requested.get("device") == "cpu",
                "CPU artifact carries a non-CPU request",
            )
            _require(
                requested.get("precision") == "double" and requested.get("mode") == "strict",
                "CPU artifact does not preserve the strict FP64 request",
            )
            _require(
                isinstance(resolved, dict)
                and resolved.get("backend") == "fem"
                and resolved.get("device") == "cpu"
                and resolved.get("precision") == "double",
                "CPU artifact carries a non-CPU resolved execution",
            )
            _require(
                "fallback" in resolved and resolved.get("fallback") in (None, "none"),
                "CPU artifact reports a fallback or omits fallback status",
            )
        return

    _require(isinstance(execution, dict), "GPU artifact is missing its per-call execution receipt")
    requested = execution.get("requested_execution")
    resolved = execution.get("resolved_execution")
    receipt = execution.get("receipt")
    _require(isinstance(requested, dict), "GPU artifact is missing requested_execution")
    _require(isinstance(resolved, dict), "GPU artifact is missing resolved_execution")
    _require(isinstance(receipt, dict), "GPU artifact is missing execution.receipt")
    _require(
        requested.get("device") == "gpu"
        and requested.get("precision") == "double"
        and requested.get("mode") == "strict",
        "GPU artifact does not preserve the strict FP64 request",
    )
    _require(
        resolved.get("backend") == "fem"
        and resolved.get("device") == "gpu"
        and resolved.get("precision") == "double",
        "GPU artifact resolved to a different backend, device, or precision",
    )
    _require(
        payload.get("resolved_backend", "fem") == "fem"
        and payload.get("resolved_device", "gpu") == "gpu"
        and payload.get("resolved_precision", "double") == "double",
        "GPU artifact legacy execution fields contradict its receipt",
    )
    executor = resolved.get("executor")
    _require(isinstance(executor, str) and executor, "GPU artifact is missing its native executor ID")
    linear_solver = resolved.get("linear_solver")
    linear_solver_execution = resolved.get("linear_solver_execution")
    _require(isinstance(linear_solver, str) and linear_solver, "GPU artifact is missing its linear solver identity")
    _require(
        isinstance(linear_solver_execution, str) and linear_solver_execution,
        "GPU artifact is missing its linear solver execution path",
    )
    if expected_executor is not None:
        _require(executor == expected_executor, f"unexpected GPU executor {executor!r}")
    if expected_linear_solver is not None:
        _require(
            resolved.get("linear_solver") == expected_linear_solver,
            "GPU artifact reports a different linear solver",
        )
    if expected_linear_solver_execution is not None:
        _require(
            resolved.get("linear_solver_execution") == expected_linear_solver_execution,
            "GPU artifact reports a different linear solver execution path",
        )
    if expected_host_solver_fallback is not None:
        _require(
            type(resolved.get("host_solver_fallback")) is bool
            and resolved.get("host_solver_fallback") is expected_host_solver_fallback,
            "GPU artifact reports an unexpected host solver fallback status",
        )
    _require(
        "fallback" in resolved and resolved.get("fallback") in (None, "none"),
        "GPU artifact reports a fallback or omits fallback status",
    )

    ordinal = resolved.get("device_ordinal")
    capability = resolved.get("compute_capability")
    uuid = resolved.get("device_uuid")
    _require(type(ordinal) is int and 0 <= ordinal < 1 << 31, "GPU artifact has no valid device ordinal")
    _require(
        isinstance(capability, list)
        and len(capability) == 2
        and all(type(value) is int and 0 <= value < 1 << 32 for value in capability)
        and capability[0] > 0,
        "GPU artifact has no valid compute capability",
    )
    _require(
        isinstance(uuid, str) and _DEVICE_UUID_RE.fullmatch(uuid) is not None and uuid != "0" * 32,
        "GPU artifact has no valid device UUID",
    )

    _require(receipt.get("precision") == "double", "native GPU receipt is not FP64")
    _require(
        type(receipt.get("device_ordinal")) is int and receipt.get("device_ordinal") == ordinal,
        "GPU receipt device ordinal disagrees with provenance",
    )
    _require(receipt.get("device_uuid") == uuid, "GPU receipt device UUID disagrees with provenance")
    _require(
        type(receipt.get("compute_major")) is int
        and type(receipt.get("compute_minor")) is int
        and (receipt.get("compute_major"), receipt.get("compute_minor")) == tuple(capability),
        "GPU receipt compute capability disagrees with provenance",
    )
    _require(type(receipt.get("fallback_count")) is int and receipt.get("fallback_count") == 0, "native GPU receipt reports a fallback")
    _require(
        type(receipt.get("kernel_count")) is int and receipt["kernel_count"] > 0,
        "native GPU receipt has no device kernel execution",
    )
    _require(
        type(receipt.get("linear_solve_count")) is int
        and receipt["linear_solve_count"] >= minimum_linear_solve_count,
        "native GPU receipt has too few device linear solves",
    )
    for key in ("h2d_bytes", "d2h_bytes", "peak_workspace_bytes"):
        _require(type(receipt.get(key)) is int and receipt[key] >= 0, f"native GPU receipt has invalid {key}")
    for key in (
        "preparation_seconds",
        "assembly_seconds",
        "iteration_seconds",
        "linear_solve_seconds",
        "total_seconds",
    ):
        value = receipt.get(key)
        _require(
            type(value) in (int, float) and math.isfinite(value) and value >= 0.0,
            f"native GPU receipt has invalid {key}",
        )
    _require(receipt["total_seconds"] > 0.0, "native GPU receipt has no elapsed execution time")
    _require_point_publication(execution, executor, expected_point_count)


def require_hill_device(
    source: dict[str, Any],
    records: list[dict[str, Any]],
    *,
    expected_device: str = "cpu",
) -> None:
    """Bind all individually checked Hill receipts to the source orbit's device."""
    _require(expected_device in {"cpu", "gpu"}, "expected device must be cpu or gpu")

    def identity(row: dict[str, Any]) -> tuple:
        execution = row.get("execution")
        _require(isinstance(execution, dict), "GPU artifact is missing execution")
        resolved = execution.get("resolved_execution")
        _require(isinstance(resolved, dict), "GPU artifact is missing resolved_execution")
        return tuple(resolved.get(key) for key in ("device_uuid", "device_ordinal", "compute_capability"))

    _require(isinstance(source, dict), "missing source orbit provenance")
    source_identity = identity(source) if expected_device == "gpu" else None
    for record in records:
        _require(isinstance(record, dict), "malformed Hill spectrum record")
        if expected_device == "cpu":
            _require(record.get("execution") is None, "CPU Hill spectrum carries an unexpected execution receipt")
        else:
            _require(identity(record) == source_identity, "Hill GPU differs from the source orbit device")


def require_source_manifest_pin(hill_manifest: dict[str, Any], source_manifest_bytes: bytes) -> str:
    """Check the Hill result's exact source-orbit manifest digest."""
    import hashlib

    digest = hashlib.sha256(source_manifest_bytes).hexdigest()
    _require(_SHA256_RE.fullmatch(digest) is not None, "source orbit manifest has an invalid SHA-256")
    _require(
        hill_manifest.get("source_orbit_manifest_sha256") == digest,
        "Floquet artifact is not pinned to the exact source orbit manifest",
    )
    return digest
