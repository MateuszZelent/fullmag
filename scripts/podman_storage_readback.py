"""Read-only evidence for a single completed DEV script in Podman storage QA.

This is a bounded check of persisted bytes. It neither admits a run, validates
its physics, nor authorizes deleting a cache or the original results.
"""
from __future__ import annotations

import argparse
import csv
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
import stat
import struct

from docker_activation_history_policy import canonical, digest, document
from docker_activation_history_storage import _directory, _raw


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def read_json(path):
    return document(_raw(path), path.name)


def inventory(root):
    """Refuse special entries and cap the diagnostic cost at a single GiB."""
    rows = {}
    total = 0

    def fail(error):
        raise error

    for directory, folders, files in os.walk(_directory(root), onerror=fail):
        for name in folders + files:
            path = Path(directory) / name
            info = path.lstat()
            regular = stat.S_ISREG(info.st_mode)
            require(name != ".fullmag-active.lock" and
                    (stat.S_ISDIR(info.st_mode) or regular and info.st_nlink == 1),
                    "Active, linked or unexpected output entry")
            if regular:
                total += info.st_size
            require(total <= 1024**3 and len(rows) < 100000, "Output exceeds readback budget")
            rows[path.relative_to(root).as_posix()] = (
                regular, info.st_dev, info.st_ino, info.st_mode, info.st_size,
                info.st_mtime_ns, info.st_ctime_ns,
            )
    return rows


def file_hash(path, expected, *, vector=False):
    _directory(path.parent)
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        def matches(info):
            return (stat.S_ISREG(info.st_mode) and info.st_nlink == 1
                    and (info.st_dev, info.st_ino, info.st_mode, info.st_size,
                         info.st_mtime_ns, info.st_ctime_ns) == expected[1:])

        require(matches(os.fstat(fd)), "Output changed before readback")
        hasher = hashlib.sha256()
        with os.fdopen(fd, "rb", closefd=False) as stream:
            left = expected[4]
            while left:
                count = min(left, 1024**2)
                block = stream.read(count)
                require(len(block) == count, "Short read")
                if vector:
                    require(all(math.isfinite(x) for x, in struct.iter_unpack("<d", block)),
                            "Nonfinite response data")
                hasher.update(block)
                left -= count
            require(not stream.read(1) and matches(os.fstat(fd)) and matches(path.lstat()),
                    "Output changed during readback")
        return hasher.hexdigest()
    finally:
        os.close(fd)


def vector_digest(path, size):
    info = path.lstat()
    require(size == info.st_size and 0 < size <= 1024**3 and size % 8 == 0,
            "Response byte count differs from the declared array")
    return file_hash(path, (True, info.st_dev, info.st_ino, info.st_mode, size,
                            info.st_mtime_ns, info.st_ctime_ns), vector=True)


def verify_response(root, manifest):
    """Check each frequency of the completed FEM sweep in both representations."""
    rows = csv.reader(io.StringIO(_raw(root / "scalars.csv").decode("utf-8")))
    header = next(rows, [])
    require(header[:2] == ["step", "time"] and len(set(header)) == len(header), "Invalid scalar columns")
    count = 0
    for row in rows:
        require(len(row) == len(header) and all(math.isfinite(float(x)) for x in row),
                "Malformed scalar sample")
        count += 1
    require(count, "No scalar samples")
    points = manifest["diagnostics"].get("completed_frequency_point_count")
    paths = manifest["artifacts"].get("frequency_point_paths")
    require(type(points) is int and points > 0 and isinstance(paths, list) and points == len(paths),
            "Invalid completed frequency count")
    names = [f"frequency_{index:04d}" for index in range(points)]
    require(paths == [f"response/frequency_points/{name}.json" for name in names],
            "Point paths differ from the ordered frequency sweep")
    for store in ("field_payloads.zarr", "field_payloads"):
        base = _directory(root / "response" / store)
        require({p.name for p in base.iterdir() if not p.name.startswith(".")} == set(names),
                "Stored fields differ from the completed frequency sweep")
    values = 0
    nodes = None
    for name in names:
        size, nodes = _verify_frequency(root, name, nodes)
        values += size
    return dict(scalar_samples=count, values=values)


def _verify_frequency(root, frequency, nodes):
    values = 0
    for name, width, raw in (("vector_xyz_complex", 3, "vector_xyz.bin"),
                             ("vector_tangent_complex", 2, "vector.bin")):
        arr = root / "response/field_payloads.zarr" / frequency / name
        spec = read_json(arr / ".zarray")
        shape = spec.get("shape")
        require(isinstance(shape, list) and len(shape) == 3 and all(type(i) is int for i in shape)
                and shape[0] > 0 and shape[1:] == [width, 2] and shape == spec.get("chunks")
                and spec.get("order") == "C" and spec.get("dtype") == "<f8" and spec.get("zarr_format") == 2
                and spec.get("compressor") is None and spec.get("filters") is None
                and spec.get("dimension_separator", ".") == ".", "Invalid complex response array")
        if nodes is None:
            nodes = shape[0]
        require(nodes == shape[0], "XYZ and tangent node counts differ")
        size = math.prod(shape) * 8
        binary = root / "response/field_payloads" / frequency / raw
        require(vector_digest(arr / "0.0.0", size) == vector_digest(binary, size),
                "Mismatched response data")
        values += math.prod(shape)
    return values, nodes


def readback(source: Path, run: str, source_sha256: str, previous=None):
    """Require the launcher's script and run pins, independent of the project ID."""
    require(re.fullmatch(r"run-live-[0-9a-f]{64}", run) and source.suffix == ".py",
            "Invalid run or script name")
    require(digest(_raw(source)) == source_sha256, "Script changed")
    zarr = _directory(source.with_suffix(".zarr"))
    selected = _directory(zarr / run)
    def root_hashes():
        return {key: digest(_raw(zarr / key)) for key in (".zgroup", ".zattrs")}

    outer = root_hashes()
    before = inventory(selected)
    attempts = [name for name, row in before.items() if not row[0] and "/" not in name]
    require(len(attempts) == 1 and attempts[0].endswith("-attempt-1"), "Expected one first attempt")
    attempt = attempts[0]
    root = selected / attempt
    for group in (zarr, selected, root):
        require(read_json(group / ".zgroup").get("zarr_format") == 2, "Not a Zarr v2 group")
    result = read_json(root / "fullmag-run.json")
    require(result.get("schema") == "fullmag.run_manifest.v1" and result.get("status") == "completed"
            and not result.get("error") and result.get("run_id") == run + "-1",
            "Incomplete or mismatched run")
    project = result["source"]
    require(project.get("kind") == "project" and project.get("project_id")
            and re.fullmatch(r"[a-f0-9]{64}", project.get("sha256", ""))
            and type(project.get("revision")) is int and project["revision"] >= 0,
            "Missing saved project identity")
    requested, resolved = result["requested"], result["resolved"]
    require(resolved.get("backend") in ("fem", "fdm") and resolved.get("device") in ("cpu", "gpu")
            and resolved.get("mode") == "strict" and resolved.get("precision") == "double"
            and all(requested.get(k) == resolved[k] for k in ("backend", "device", "mode", "precision")),
            "Unconfirmed execution lane")
    storage = read_json(root / "output-storage.json")
    receipt = read_json(root / "run.json")
    target = storage["resolved"]
    require(storage.get("schema") == "fullmag.output_storage.resolved.v1" and storage.get("state") == "succeeded"
            and receipt.get("schema") == "fullmag.accepted_project_output.v1"
            and receipt.get("resolved_output_storage") == target and target.get("data_format") == "zarr"
            and target.get("run_id") == result["run_id"]
            and target.get("output_dir") == f"/opt/fullmag/script-output/{zarr.name}/{run}/{attempt}",
            "Output binding differs")
    declared = set()
    for entry in result["outputs"]:
        name = entry["path"]
        item = before.get(f"{attempt}/{name}")
        require(name not in declared and item and item[0] == (entry["kind"] != "zarr_store")
                and (not item[0] or item[4] > 0), "Missing, duplicate or unsafe declared output")
        declared.add(name)
    require("output-storage.json" in declared and
            any(name in declared for name in ("solver/m_final.json", "m_final.json")), "No final field")
    metrics = {}
    if attempt.startswith("frequency_response-"):
        require({"scalars.csv", "response/field_payloads.zarr"} <= declared, "Missing response declaration")
        family = read_json(root / "frequency_domain/manifest.v1.json")
        require(family.get("run_id") == run and family.get("complete") is True
                and family.get("status") == "ready" and family.get("stage_id") == attempt.removesuffix("-attempt-1")
                and family["resolved_execution"]["resolved_execution_lane"] == "production_" + resolved["device"],
                "Response identity mismatch")
        require(resolved["backend"] == "fem", "Unexpected response backend")
        metrics = verify_response(root, family)
    hashes = {name: file_hash(selected / name, row) for name, row in sorted(before.items()) if row[0]}
    require(inventory(selected) == before and root_hashes() == outer and digest(_raw(source)) == source_sha256,
            "Output or source changed while reading")
    pin = digest(canonical([source_sha256, run, outer, hashes]))
    require(previous is None or pin == previous, "Previous readback differs")
    return dict(sha256=pin, run=run, source_sha256=source_sha256, files=len(hashes) + len(outer),
                lane=resolved, metrics=metrics, authorizes_deletion=False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("--run", required=True)
    parser.add_argument("--source-sha256", required=True)
    parser.add_argument("--previous")
    args = parser.parse_args()
    print(json.dumps(readback(args.source.absolute(), args.run, args.source_sha256, args.previous), sort_keys=True))
