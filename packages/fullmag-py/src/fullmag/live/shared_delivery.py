"""Integrity checks before a Shared Runner client acknowledges local delivery."""
from __future__ import annotations

import hashlib
import json
from pathlib import Path, PurePosixPath
from typing import Any

from .sweep import ArtifactIntegrityError

_BLOCK = 4 * 1024**2
_REPORT = "results.zarr/fullmag-run.json"


def _digest(obj: dict) -> str:
    raw = json.dumps(obj, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(raw.encode()).hexdigest()


def _require(condition: bool) -> None:
    if not condition:
        raise ArtifactIntegrityError("Shared Runner result does not match the submitted execution")


def verify_shared_delivery(
    directory: Path, *, snapshot: dict[str, Any], step: dict[str, Any], manifest: dict[str, Any]
) -> dict[str, Any]:
    """Check a private download against the accepted step and original wire input.

    The caller must match the delivery and client IDs before download and use
    a private directory. This function never initiates a remote ACK or cleanup.
    """
    _require(step["state"] == "completed" and _digest(manifest) == step["manifest_sha256"])
    _require(manifest["schema"] == "fullmag.runner_output.v1")
    _require(manifest["execution_id"] == step["execution_id"])
    _require(manifest["run_id"] == step["run_id"] == snapshot["run_id"])
    _require(_digest(snapshot) == step["input_sha256"] == manifest["input_sha256"])
    intent = snapshot["execution"]
    resolved = manifest["resolved"]
    _require(manifest["requested"] == intent and resolved["backend"] == intent["method"])
    _require(resolved["precision"] == intent["precision"] and resolved["mode"] == "strict")
    _require(resolved["device"] == snapshot["resolved_device"] and resolved["fallback"] is None)
    root = Path(directory).resolve(strict=True)
    records = {}
    remaining = snapshot["budget_bytes"]
    for item in manifest["files"]:
        name = item["path"]
        rel = PurePosixPath(name)
        _require(bool(rel.parts) and not rel.is_absolute() and rel.as_posix() == name
                 and ".." not in rel.parts and "\\" not in name and ":" not in name
                 and name not in records)
        path = root.joinpath(*rel.parts)
        _require(path.resolve(strict=True) == path and path.is_file())
        size = item["size"]
        _require(type(size) is int and 0 <= size <= remaining and path.stat().st_size == size)
        remaining -= size
        _require(len(item["parts"]) == (size + _BLOCK - 1) // _BLOCK)
        digest = hashlib.sha256()
        with path.open("rb") as stream:
            for index, expected in enumerate(item["parts"]):
                block = stream.read(_BLOCK)
                _require(len(block) == min(_BLOCK, size - index * _BLOCK))
                _require(hashlib.sha256(block).hexdigest() == expected)
                digest.update(block)
            _require(not stream.read(1))
        _require(digest.hexdigest() == item["sha256"])
        records[name] = item
    _require({"input.json", "stage.py", _REPORT} <= records.keys())
    _require(records["input.json"]["sha256"] == step["input_sha256"])
    _require(records["stage.py"]["size"] > 0 and records["stage.py"]["sha256"] == manifest["script_sha256"])
    for mesh in snapshot.get("meshes", []):
        _require(records.get(mesh["name"], {}).get("sha256") == mesh["sha256"])
    if snapshot.get("predecessor"):
        _require(records.get("previous.json", {}).get("sha256") == snapshot["predecessor"]["sha256"])
    if snapshot["require_final"]:
        _require(records.get("results.zarr/artifacts/m_final.json", {}).get("size", 0) > 0)
    _require(0 < records[_REPORT]["size"] <= 16 * 1024**2)
    report = json.loads((root / _REPORT).read_bytes())
    _require(report["schema"] == "fullmag.run_manifest.v1" and report["status"] == "completed")
    _require(bool(report["run_id"]) and report["run_id"] == manifest["solver_run_id"])
    _require(report["resolved"] == resolved and report["source"]["sha256"] == manifest["script_sha256"])
    return report
