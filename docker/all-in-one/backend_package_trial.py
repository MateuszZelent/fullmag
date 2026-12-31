"""Measure post-link copies inside the existing group's private named volume.

No package candidate marker, production receipt, Cargo workspace or shared
publisher is involved. A crash leaves at most one isolated staging directory.
Never adopt a previous stage, even when it contains a plausible owner record.
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import resource
import stat
import subprocess
import tempfile
import time
from contextlib import contextmanager

from backend_package_metrics import PackageMetricsError, _elf, _open_artifact, _stamp, measure_package
import backend_package_profile as policy


SCHEMA = "fullmag.dev-package-trial.v1"


def _compress(source: int, target: int) -> None:
    """The tool only sees a private anonymous copy and a new private output."""
    try:
        process = subprocess.run(
            ["/usr/bin/objcopy", "--compress-debug-sections=zlib",
             f"/proc/self/fd/{source}", f"/proc/self/fd/{target}"],
            pass_fds=(source, target), timeout=600, check=True,
            stdin=subprocess.DEVNULL, capture_output=True,
            env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"},
        )
        if process.stderr or process.stdout:
            raise policy.PackageProfileError("objcopy emitted unexpected diagnostics")
    except (OSError, subprocess.SubprocessError) as error:
        raise policy.PackageProfileError("private objcopy trial failed") from error


def _identity(metadata):
    return metadata.st_dev, metadata.st_ino, stat.S_IFMT(metadata.st_mode), metadata.st_uid, metadata.st_gid


class _PrivateStage:
    """Track only entries created in this process under an exclusive lock."""

    def __init__(self, path):
        self.path = path
        self.entries = {}

    def add(self, path, metadata):
        if not (stat.S_ISDIR(metadata.st_mode) or stat.S_ISREG(metadata.st_mode)):
            raise policy.PackageProfileError("unexpected trial entry type")
        if path in self.entries or (self.entries and metadata.st_dev != self.entries[self.path][0]):
            raise policy.PackageProfileError("unexpected existing or cross-device trial path")
        self.entries[path] = _identity(metadata)

    def verify(self, path):
        info = path.lstat()
        if (_identity(info) != self.entries[path]
                or (stat.S_ISREG(info.st_mode) and info.st_nlink != 1)):
            raise policy.PackageProfileError("trial entry replaced or linked outside its private stage")

    @contextmanager
    def output(self, relative):
        path = self.path / relative
        parent = self.path
        self.verify(parent)
        for part in Path(relative).parts[:-1]:
            parent /= part
            if parent not in self.entries:
                parent.mkdir(mode=0o700)
                self.add(parent, parent.lstat())
            self.verify(parent)
        fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_RDWR | os.O_CLOEXEC, 0o600)
        try:
            self.add(path, os.fstat(fd))
            self.verify(path)
            yield fd
            self.verify(path)
        finally:
            os.close(fd)

    def close(self):
        for path in self.entries:
            self.verify(path)
            if stat.S_ISDIR(self.entries[path][2]) and any(child not in self.entries for child in path.iterdir()):
                raise policy.PackageProfileError("unknown contents in trial stage, preserving it")
        for path in reversed(self.entries):
            self.verify(path)
            if stat.S_ISDIR(self.entries[path][2]):
                path.rmdir()
            else:
                path.unlink()


def _copy(fd, output, size, expected):
    digest = hashlib.sha256()
    remaining = size
    while remaining:
        data = os.read(fd, min(1024**2, remaining))
        if not data:
            raise policy.PackageProfileError("short trial input")
        digest.update(data)
        remaining -= len(data)
        view = memoryview(data)
        while view:
            written = os.write(output, view)
            if written <= 0:
                raise policy.PackageProfileError("short trial write")
            view = view[written:]
    if digest.hexdigest() != expected or os.read(fd, 1):
        raise policy.PackageProfileError("trial input differs from verified package")


def _copy_artifact(stage, root, record, compact):
    relative = record["path"]
    transform = compact and (relative.startswith("bin/") or relative == "_fullmag_core.so")
    extra = 0
    with _open_artifact(root, relative) as (source, original), stage.output(relative) as target:
        if transform:
            # Even a defective external tool cannot modify current through its input.
            with tempfile.TemporaryFile(dir=stage.path) as scratch:
                _copy(source, scratch.fileno(), record["size"], record["sha256"])
                temporary = os.fstat(scratch.fileno())
                if (temporary.st_nlink or os.fstat(target).st_nlink != 1
                        or temporary.st_size != record["size"] or os.fstat(target).st_size):
                    raise policy.PackageProfileError("trial tool requires exclusive temporary files")
                extra = temporary.st_blocks * 512
                before = _elf(scratch.fileno(), temporary.st_size)
                _compress(scratch.fileno(), target)
                after = _elf(target, os.fstat(target).st_size)
                if (not before.get("build_id") or any(before.get(key) != after.get(key) for key in (
                        "build_id", "bits", "loadable_sections", "nobits_bytes",
                        "dynamic_symbol_table_bytes", "symbol_table_bytes", "dwarf_uncompressed_bytes"))):
                    raise policy.PackageProfileError("objcopy changed ELF identity, diagnostics or layout")
        else:
            _copy(source, target, record["size"], record["sha256"])
        stage.verify(stage.path / relative)
        if os.fstat(target).st_nlink != 1 or _stamp(os.fstat(source)) != _stamp(original):
            raise policy.PackageProfileError("package input changed or temporary output was shared")
        os.fchmod(target, 0o700 if record["mode"] == "100755" else 0o600)
        os.fsync(target)
        return os.fstat(target).st_blocks * 512, extra


def _usage():
    # Linux accounts reaped children here, including the invoked objcopy.
    cpu = [resource.getrusage(who) for who in (resource.RUSAGE_SELF, resource.RUSAGE_CHILDREN)]
    counters = dict(line.split(": ", 1) for line in Path("/proc/self/io").read_text().splitlines())
    return round(sum(c.ru_utime + c.ru_stime for c in cpu) * 1_000_000_000), int(counters["write_bytes"])


def _trial(b, requested):
    if (os.environ.get("FULLMAG_PRIVATE_GROUP_STORAGE") != "group-volume-v1"
            or os.environ.get("FULLMAG_BACKEND_CARGO_PROFILE") != "backend-dev"):
        b._fail("private measurements require a managed backend-dev group")
    # Read the existing cache identity without refreshing any managed record.
    cache, _ = b._read_json(b.CACHE_RECEIPT_PATH, "existing backend cache receipt", 128 * 1024)
    if (cache.get("schema") != b.BACKEND_CACHE_RECEIPT_SCHEMA or cache.get("cargo_profile") != "backend-dev"
            or not cache.get("unit_key") or cache["unit_key"] != os.environ.get("FULLMAG_BACKEND_CACHE_UNIT_KEY")
            or not b.IMAGE_RE.fullmatch(str(cache.get("runtime_image_id")))
            or cache["runtime_image_id"] != os.environ.get("FULLMAG_BACKEND_RUNTIME_IMAGE_ID")):
        b._fail("inconsistent DEV package trial binding")
    journal = b.PACKAGE_ROOT / b.PACKAGE_DEVELOPMENT_DIRNAME / b.PACKAGE_ROTATION_JOURNAL_NAME
    if journal.exists() or journal.is_symlink():
        b._fail("package rotation pending")
    _, toolchain = b._toolchain_identity()
    architectures = b._dev_cuda_architectures()
    profile = policy.trial_profile(requested, toolchain, architectures)
    receipt, raw, children = b._validated_package(
        b.PACKAGE_ROOT, "current package for trial", exclude_development_control=True)
    build = receipt.get("build", {})
    if (build.get("cargo_profile") != "backend-dev" or build.get("cuda_architectures") != architectures
            or build.get("package_profile", policy.baseline()) != policy.baseline()
            or receipt.get("toolchain") != toolchain):
        b._fail("trial requires the exact pinned baseline build")
    # Check every path before it can determine a staging filename.
    measure_package(b.PACKAGE_ROOT, receipt)
    records = receipt["artifacts"]
    # Allow output growth and one anonymous private input, plus report space.
    reserve = 2 * sum(record["size"] for record in records) + max(r["size"] for r in records) + 8 * 1024**2
    b._preflight_candidate_storage(b.BUILD_ROOT, {"artifacts": [{"size": reserve}]})
    compact = requested == policy.CANDIDATE
    checksum = b._sha256_bytes(raw)
    stage = _PrivateStage(b.BUILD_ROOT / "package-trial-v1")
    cpu, written = _usage()
    started = time.monotonic_ns()
    try:
        stage.path.mkdir(mode=0o700)
    except FileExistsError:
        b._fail("existing trial stage preserved, manual recovery required")
    stage.add(stage.path, stage.path.lstat())
    try:
        marker = stage.path / "owner.json"
        b._write_json(marker, {"schema": "fullmag.dev-package-trial-owner.v1", "state": "measuring",
                               "profile": requested, "receipt_sha256": checksum}, "trial stage owner")
        stage.add(marker, marker.lstat())
        b._fsync_directory(stage.path, "package trial stage")
        b._fsync_directory(b.BUILD_ROOT, "private backend build root")
        allocated = peak = 0
        for record in records:
            amount, extra = _copy_artifact(stage, b.PACKAGE_ROOT, record, compact)
            allocated += amount
            peak = max(peak, allocated + extra)
        validation_started = time.monotonic_ns()
        search_paths = policy.measure_trial_copy(stage.path, b.REQUIRED_PACKAGE_PATHS, compact=compact,
                                                  original=b.PACKAGE_ROOT)
        hash_started = time.monotonic_ns()
        artifacts = b._hash_package(stage.path)
        hash_ns = time.monotonic_ns() - hash_started
        if not compact and artifacts != records:
            b._fail("baseline trial copy lost fidelity")
        # This structure is local to the measuring function, never a build receipt on disk.
        metrics = measure_package(stage.path, {**receipt, "artifacts": artifacts,
                                               "build": {**build, "package_profile": profile}})
        validation_ns = time.monotonic_ns() - validation_started - hash_ns
        _, current, after = b._validated_package(
            b.PACKAGE_ROOT, "current package after trial", exclude_development_control=True)
        if current != raw or after != children:
            b._fail("current package changed during trial")
    finally:
        stage.close()
        b._fsync_directory(b.BUILD_ROOT, "private backend build root")
    cpu_after, written_after = _usage()
    if cpu_after < cpu or written_after < written:
        b._fail("nonmonotonic trial resource counters")
    report = {
        "schema": SCHEMA, "state": "measured", "qualification": "NOT VERIFIED", "published": False,
        "strategy": "candidate-zlib" if compact else "baseline",
        "debug_evidence": "decoded-sections-sha256", "stack_qualification": "NOT VERIFIED",
        "build_inputs_sha256": b._sha256_bytes(b._canonical({
            "receipt_sha256": checksum, "runtime_image_id": cache["runtime_image_id"], "tools": profile["tools"],
        })),
        "source_receipt_sha256": checksum, "metrics": metrics, "search_paths": search_paths,
        "observations": {"elapsed_ns": time.monotonic_ns() - started, "hash_ns": hash_ns,
                         "cpu_ns": cpu_after - cpu, "written_bytes": written_after - written,
                         "validation_ns": validation_ns, "peak_staged_payload_bytes": peak,
                         "space_preflight_bytes": reserve},
    }
    directory = b._ensure_directory(b.BACKEND_CONTROL_ROOT / "package-trials", "package trial reports")
    destination = directory / (requested + ".json")
    if destination.exists() or destination.is_symlink():
        info = destination.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
            b._fail("unsafe trial report")
        previous, _ = b._read_json(destination, "previous package trial", 8 * 1024**2)
        if previous.get("schema") != SCHEMA or previous.get("strategy") != report["strategy"]:
            b._fail("foreign trial report")
    b._write_json(destination, report, "DEV package trial")
    b._fsync_directory(directory, "package trial reports")
    return report


def run(b, args):
    try:
        with b._runtime_build_lock(b.BUILD_ROOT):
            report = _trial(b, args.profile)
    except b.BackendBuildBusy:
        return 75
    except (policy.PackageProfileError, PackageMetricsError) as error:
        b._fail(str(error))
    print(json.dumps(report, sort_keys=True))
    return 0
