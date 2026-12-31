"""Measure a verified DEV artifact inventory without executing binaries.

The caller supplies the verified receipt under its inventory/build lease. SHA-256
values are borrowed from that evidence, never inferred from ELF headers. These
diagnostics neither attest a package nor authorize retention or publication.
"""

from __future__ import annotations

from collections import defaultdict
from collections.abc import Mapping
from contextlib import contextmanager
import hashlib
import os
from pathlib import Path, PurePosixPath
import re
import stat
import struct
from typing import Any, TypedDict
import zlib


TARGET_BYTES = 2_000_000_000
MAX_ARTIFACTS = 256
MAX_SECTIONS = 4096
MAX_AUX_BYTES = 1024 * 1024
SHT_SYMTAB, SHT_NOTE, SHT_NOBITS, SHT_DYNSYM = 2, 7, 8, 11
SHF_ALLOC, SHF_COMPRESSED = 2, 0x800


class PackageMetricsError(RuntimeError):
    """Incomplete, unstable or malformed input. No usable measurement."""


class PackageMetricsV1(TypedDict):
    schema: str
    logical_bytes: int
    allocated_unique_bytes: int
    inode_count: int
    shared_link_bytes: int
    dwarf_bytes: int
    symbol_table_bytes: int
    diagnostic_bytes: int
    target_bytes: int
    target_met: bool
    profile: dict[str, Any]
    files: list[dict[str, Any]]


@contextmanager
def _open_artifact(root: Path, relative: str):
    """Resolve each component beneath a real directory, including root ancestors."""
    flags = os.O_CLOEXEC | os.O_RDONLY | os.O_NOFOLLOW
    directory = os.open("/", flags | os.O_DIRECTORY)
    try:
        parts = PurePosixPath(relative).parts
        for name in (*root.parts[1:], *parts[:-1]):
            child = os.open(name, flags | os.O_DIRECTORY, dir_fd=directory)
            os.close(directory)
            directory = child
        fd = os.open(parts[-1], flags | os.O_NONBLOCK, dir_fd=directory)
        try:
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode):
                raise PackageMetricsError("artifact is not a regular file")
            yield fd, info
        finally:
            os.close(fd)
    finally:
        os.close(directory)


def _build_ids(notes: bytes, endian: str) -> set[str]:
    cursor = 0
    values = set()
    while cursor < len(notes):
        if len(notes) - cursor < 12:
            if not any(notes[cursor:]):
                break
            raise PackageMetricsError("truncated ELF note")
        namesz, descsz, kind = struct.unpack_from(endian + "III", notes, cursor)
        name = cursor + 12
        desc = name + ((namesz + 3) & ~3)
        cursor = desc + ((descsz + 3) & ~3)
        if cursor > len(notes):
            raise PackageMetricsError("ELF note exceeds section")
        if kind == 3 and notes[name:name + namesz] == b"GNU\0":
            if not 1 <= descsz <= 128:
                raise PackageMetricsError("invalid GNU build ID")
            values.add(notes[desc:desc + descsz].hex())
    return values


def _decoded_sha256(read, offset, length, algorithm, expected):
    """Stream a single section with fixed memory and a declared output bound."""
    if algorithm not in (None, "zlib", "gnu-zlib"):
        raise PackageMetricsError("unsupported diagnostic compression")
    decoder = zlib.decompressobj() if algorithm else None
    digest = hashlib.sha256()
    remaining = expected
    while length:
        count = min(MAX_AUX_BYTES, length)
        chunk = read(offset, count)
        length -= count
        offset += count
        while chunk:
            if decoder:
                try:
                    data = decoder.decompress(chunk, min(remaining + 1, MAX_AUX_BYTES))
                except zlib.error as error:
                    raise PackageMetricsError("invalid compressed diagnostic section") from error
                if decoder.unused_data or (not data and len(decoder.unconsumed_tail) == len(chunk)):
                    raise PackageMetricsError("unconsumed diagnostic data")
                chunk = decoder.unconsumed_tail
            else:
                data, chunk = chunk, b""
            remaining -= len(data)
            if remaining < 0:
                raise PackageMetricsError("expanded diagnostic section exceeds its declared size")
            digest.update(data)
    if remaining or (decoder and not decoder.eof):
        raise PackageMetricsError("incomplete diagnostic section")
    return digest.hexdigest()


def _elf(fd: int, size: int, *, verify_dwarf: bool = False) -> dict[str, Any]:
    """Read bounded metadata. Only explicit private trials decode diagnostic sections."""
    def read(offset: int, length: int) -> bytes:
        if length > MAX_AUX_BYTES or offset + length > size:
            raise PackageMetricsError("ELF metadata out of bounds")
        data = os.pread(fd, length, offset)
        if len(data) != length:
            raise PackageMetricsError("short ELF metadata read")
        return data

    ident = read(0, min(16, size))
    if ident[:4] != b"\x7fELF":
        return {"state": "not-elf"}
    if len(ident) < 16 or ident[4] not in (1, 2) or ident[5] not in (1, 2) or ident[6] != 1:
        raise PackageMetricsError("invalid ELF identification")
    wide = ident[4] == 2
    endian = "<" if ident[5] == 1 else ">"
    header = struct.Struct(endian + ("HHIQQQIHHHHHH" if wide else "HHIIIIIHHHHHH"))
    section = struct.Struct(endian + ("IIQQQQIIQQ" if wide else "IIIIIIIIII"))
    fields = header.unpack(read(16, header.size))
    offset, stride, count, names_index = fields[5], *fields[-3:]
    result = dict(state="no-sections", bits=64 if wide else 32, build_id=None,
                  allocated_section_bytes=0, nobits_bytes=0, dwarf_bytes=0,
                  dwarf_uncompressed_bytes=0, symbol_table_bytes=0, dynamic_symbol_table_bytes=0,
                  compression=[], dwarf_sections=[], loadable_sections=[])
    if not offset and not count and not names_index:
        return result
    if offset < 16 + header.size or stride != section.size:
        raise PackageMetricsError("invalid ELF section table")
    first = section.unpack(read(offset, stride))
    count = count or first[5]  # Extended section count and SHN_XINDEX.
    if names_index == 0xffff:
        names_index = first[6]
    if not 0 < count <= MAX_SECTIONS or names_index >= count:
        raise PackageMetricsError("unsupported ELF section count or name table index")
    entries = list(section.iter_unpack(read(offset, count * stride)))
    if not names_index:
        result["state"] = "no-section-names"
        return result
    strings = entries[names_index]
    if strings[1] != 3 or strings[2] & SHF_COMPRESSED:
        raise PackageMetricsError("invalid ELF name table")
    names = read(strings[4], strings[5])
    compression, build_ids = set(), set()
    note_bytes = 0
    for name_index, kind, flags, address, start, length, *_ in entries[1:]:
        end = names.find(b"\0", name_index, name_index + 256)
        if end == -1:
            raise PackageMetricsError("invalid ELF section name")
        name = names[name_index:end].decode("ascii", "replace")
        if kind == SHT_NOBITS:
            result["nobits_bytes"] += length
            continue
        if start + length > size:
            raise PackageMetricsError("ELF section exceeds artifact")
        if flags & SHF_ALLOC:
            result["allocated_section_bytes"] += length
            result["loadable_sections"].append({"name": name, "bytes": length, "address": address})
        if kind == SHT_SYMTAB:
            result["symbol_table_bytes"] += length
        elif kind == SHT_DYNSYM:
            result["dynamic_symbol_table_bytes"] += length
        if kind == SHT_NOTE and name == ".note.gnu.build-id":
            note_bytes += length
            if note_bytes > MAX_AUX_BYTES:
                raise PackageMetricsError("excessive ELF notes")
            build_ids.update(_build_ids(read(start, length), endian))
        if not name.startswith((".debug_", ".zdebug_")):
            continue
        algorithm, unpacked = None, length
        if flags & SHF_COMPRESSED:
            chdr = struct.Struct(endian + ("I4xQQ" if wide else "III"))
            if length <= chdr.size:
                raise PackageMetricsError("truncated compressed section")
            code, unpacked, _ = chdr.unpack(read(start, chdr.size))
            algorithm = {1: "zlib", 2: "zstd"}.get(code, f"unknown-{code}")
        elif name.startswith(".zdebug_"):
            if length <= 12 or read(start, 4) != b"ZLIB":
                raise PackageMetricsError("invalid GNU compressed section")
            algorithm = "gnu-zlib"
            unpacked = int.from_bytes(read(start + 4, 8), "big")
        if algorithm:
            compression.add(algorithm)
        result["dwarf_bytes"] += length
        result["dwarf_uncompressed_bytes"] += unpacked
        row = {"name": name, "bytes": length, "uncompressed_bytes": unpacked, "compression": algorithm}
        if verify_dwarf:
            if result["dwarf_uncompressed_bytes"] > 4 * 1024**3:
                raise PackageMetricsError("per-file diagnostic comparison budget exceeded")
            prefix = 12 if algorithm == "gnu-zlib" else chdr.size if algorithm else 0
            row["decoded_sha256"] = _decoded_sha256(read, start + prefix, length - prefix, algorithm, unpacked)
        result["dwarf_sections"].append(row)
    if len(build_ids) > 1:
        raise PackageMetricsError("conflicting ELF build IDs")
    result.update(state="measured", build_id=next(iter(build_ids), None),
                  compression=sorted(compression))
    return result


def _stamp(info: os.stat_result) -> tuple[int, ...]:
    return (info.st_dev, info.st_ino, info.st_size, info.st_blocks, info.st_mode, info.st_nlink,
            info.st_ctime_ns, info.st_mtime_ns)


def _measure(root: Path, manifest: Mapping[str, Any]) -> PackageMetricsV1:
    receipt = manifest.get("receipt", manifest)
    if (not root.is_absolute() or ".." in root.parts or not isinstance(receipt, Mapping)
            or receipt.get("schema") != "fullmag.direct-compose.backend-build-receipt.v1"
            or receipt.get("state") != "succeeded" or not isinstance(receipt.get("build"), dict)
            or not isinstance(receipt["build"].get("cargo_profile"), str)):
        raise PackageMetricsError("expected an absolute root and verified backend receipt")
    records = receipt.get("artifacts")
    if not isinstance(records, list) or not 1 <= len(records) <= MAX_ARTIFACTS:
        raise PackageMetricsError("missing or unbounded artifact inventory")
    by_inode, by_content = defaultdict(list), defaultdict(list)
    stamps, files, unique = {}, {}, {}
    for record in records:
        if not isinstance(record, Mapping):
            raise PackageMetricsError("invalid artifact record")
        path, digest = record.get("path"), record.get("sha256")
        if (not isinstance(path, str) or not path or len(path) > 1024 or path.startswith("/")
                or "\\" in path or "\0" in path or path in stamps or path == "."
                or ".." in PurePosixPath(path).parts or str(PurePosixPath(path)) != path
                or not isinstance(digest, str) or not re.fullmatch("[0-9a-f]{64}", digest)
                or type(record.get("size")) is not int):
            raise PackageMetricsError("unsafe, duplicate or unverified artifact")
        with _open_artifact(root, path) as (fd, info):
            mode = "100755" if info.st_mode & 0o111 else "100644"
            if info.st_size != record["size"] or mode != record.get("mode"):
                raise PackageMetricsError("artifact differs from receipt")
            inode = (info.st_dev, info.st_ino)
            stamps[path] = _stamp(info)
            if inode not in unique:
                unique[inode] = dict(logical_bytes=info.st_size, allocated_bytes=info.st_blocks * 512,
                                     link_count=info.st_nlink, sha256=digest, elf=_elf(fd, info.st_size))
            elif unique[inode]["sha256"] != digest:
                raise PackageMetricsError("hardlink hashes disagree")
            if _stamp(os.fstat(fd)) != stamps[path]:
                raise PackageMetricsError("artifact changed during measurement")
            files[path] = {"path": path, **unique[inode]}
            by_inode[inode].append(path)
            by_content[digest, info.st_size, mode].append(path)
    for paths in by_content.values():
        for path in paths:
            with _open_artifact(root, path) as (_, info):
                if _stamp(info) != stamps[path]:
                    raise PackageMetricsError("artifact was replaced during measurement")
            aliases = by_inode[stamps[path][:2]]
            files[path].update(alias_paths=sorted(set(aliases) - {path}),
                               duplicate_paths=sorted(set(paths) - set(aliases)))
    total = sum(item["logical_bytes"] for item in files.values())
    diagnostics = sum(item["logical_bytes"] for path, item in files.items()
                      if path.endswith((".debug", ".dwo", ".dwp")))
    return PackageMetricsV1(
        schema="fullmag.package-metrics.v1", profile=dict(receipt["build"]),
        logical_bytes=total, diagnostic_bytes=diagnostics,
        allocated_unique_bytes=sum(item["allocated_bytes"] for item in unique.values()),
        shared_link_bytes=sum(item["allocated_bytes"] for item in unique.values()
                              if item["link_count"] > 1),
        inode_count=len(unique),
        dwarf_bytes=sum(item["elf"].get("dwarf_bytes", 0) for item in unique.values()),
        symbol_table_bytes=sum(item["elf"].get("symbol_table_bytes", 0) for item in unique.values()),
        target_bytes=TARGET_BYTES, target_met=total < TARGET_BYTES,
        files=[files[path] for path in sorted(files)],
    )


def measure_package(root: Path, verified_manifest: Mapping[str, Any]) -> PackageMetricsV1:
    """Count all manifest paths logically, and allocated blocks once per inode."""
    if not isinstance(verified_manifest, Mapping):
        raise PackageMetricsError("invalid package manifest")
    try:
        return _measure(Path(root), verified_manifest)
    except OSError as error:
        raise PackageMetricsError("cannot inspect package safely") from error


def compare_trials(baseline: Mapping[str, Any], candidate: Mapping[str, Any]) -> dict[str, Any]:
    """Compare one paired observation. A measurement is never a rollout decision.

    The trusted test harness pins inputs_sha256 to the checkout, engine, image,
    hardware and cache state, excluding only the packaging choice. All retained
    symbols must be present in the measured inventory, including split files.
    """
    costs = ("cpu_ns", "written_bytes", "peak_temporary_bytes", "link_ns",
             "hash_ns", "validation_ns", "startup_ns")
    strategies = ("link-zlib", "candidate-zlib", "split-debug", "reduced-helper-debug")
    if (baseline.get("strategy") != "baseline" or candidate.get("strategy") not in strategies
            or not isinstance(baseline.get("inputs_sha256"), str)
            or not re.fullmatch("[0-9a-f]{64}", baseline["inputs_sha256"])
            or baseline["inputs_sha256"] != candidate.get("inputs_sha256")):
        raise PackageMetricsError("paired trials require the same pinned inputs")
    profiles = []
    for trial in (baseline, candidate):
        data, cost = trial.get("metrics"), trial.get("costs")
        if (not isinstance(data, Mapping) or data.get("schema") != "fullmag.package-metrics.v1"
                or not isinstance(data.get("profile"), dict) or not isinstance(cost, Mapping)
                or data["profile"].get("cargo_profile") != "backend-dev"
                or any(type(cost.get(k)) is not int or cost[k] < 0 for k in costs)
                or any(type(data.get(k)) is not int or data[k] < 0
                       for k in ("allocated_unique_bytes", "logical_bytes", "diagnostic_bytes"))):
            raise PackageMetricsError("incomplete DEV trial observation")
        profiles.append({k: v for k, v in data["profile"].items() if k != "package_profile"})
    before, after = baseline["metrics"], candidate["metrics"]
    if profiles[0] != profiles[1] or (candidate["strategy"] == "split-debug" and not after["diagnostic_bytes"]):
        raise PackageMetricsError("different build profiles or missing companion symbols")
    return {
        "schema": "fullmag.package-comparison.v1",
        "inputs_sha256": baseline["inputs_sha256"],
        "strategy": candidate["strategy"],
        "saved_logical_bytes": before["logical_bytes"] - after["logical_bytes"],
        "saved_allocated_bytes": before["allocated_unique_bytes"] - after["allocated_unique_bytes"],
        "cost_deltas": {k: candidate["costs"][k] - baseline["costs"][k] for k in costs},
        "qualification": "NOT VERIFIED",
    }
