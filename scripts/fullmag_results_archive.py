#!/usr/bin/env python3
"""Host-only lazy restore broker for archived Fullmag results."""

from __future__ import annotations

import argparse
import ctypes
import datetime as dt
import errno
import fcntl
import hashlib
import json
import os
import re
import shutil
import signal
import socket
import stat
import sys
import tarfile
import tempfile
import threading
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
from typing import Any

CATALOG_NAME = "archived-results.json"
CATALOG_SCHEMA = "fullmag.archived_results.v1"
RUN_SCHEMA = "fullmag.run_manifest.v1"
RESTORE_SCHEMA = "fullmag.result_restore.v1"
SOCKET_NAME = ".fullmag-result-archive.sock"
RESTORE_DIR_NAME = "archive-restores"
RESTORE_MARKER = ".fullmag-restore.json"
LOCK_NAME = ".broker.lock"
SHA256_RE = re.compile(r"[0-9a-f]{64}\Z")
WORKSPACE_RE = re.compile(r"fullmag-(?:master|worktree-[A-Za-z0-9._-]+)\Z")
LOCAL_FILESYSTEMS = {"ext4", "xfs", "btrfs"}
REMOTE_FILESYSTEMS = {"cifs", "smb3", "nfs", "nfs4", "9p"}
MAX_CATALOG_BYTES = 64 * 1024 * 1024
MAX_RECEIPT_BYTES = 1024 * 1024
MAX_MANIFEST_BYTES = 1024 * 1024
MAX_REQUEST_BYTES = 64 * 1024
MAX_MEMBERS = 500_000
COPY_CHUNK = 1024 * 1024
MAX_CLIENTS = 16


class BrokerError(Exception):
    def __init__(self, kind: str, message: str):
        super().__init__(message)
        self.kind = kind
        self.message = message


@dataclass(frozen=True)
class ArchiveRecord:
    key: str
    run_id: str
    source_folder: str
    completed_at: str
    archive_bytes: int
    archive_relative_path: str
    archive_sha256: str
    manifest_sha256: str
    original_prefix: str

    def identity(self) -> dict[str, Any]:
        return {
            "id": self.key,
            "run_id": self.run_id,
            "source_folder": self.source_folder,
            "completed_at": self.completed_at,
            "archive_bytes": self.archive_bytes,
            "archive_relative_path": self.archive_relative_path,
            "archive_sha256": self.archive_sha256,
            "manifest_sha256": self.manifest_sha256,
            "original_prefix": self.original_prefix,
        }

    @property
    def identity_sha256(self) -> str:
        raw = json.dumps(
            self.identity(), sort_keys=True, separators=(",", ":"), ensure_ascii=False
        ).encode("utf-8")
        return hashlib.sha256(raw).hexdigest()


def _absolute(path: Path) -> Path:
    return Path(os.path.abspath(os.path.expanduser(os.fspath(path))))


def _decode_mount_field(value: str) -> str:
    return (
        value.replace(r"\040", " ")
        .replace(r"\011", "\t")
        .replace(r"\012", "\n")
        .replace(r"\134", "\\")
    )


def _mount_filesystem(path: Path) -> str | None:
    try:
        target = path.resolve(strict=True)
        rows: list[tuple[int, int, str]] = []
        with open("/proc/self/mountinfo", "r", encoding="utf-8") as handle:
            for index, line in enumerate(handle):
                before, separator, after = line.rstrip("\n").partition(" - ")
                if not separator:
                    continue
                pre = before.split()
                post = after.split()
                if len(pre) < 5 or not post:
                    continue
                mount_point = Path(_decode_mount_field(pre[4]))
                if target == mount_point or target.is_relative_to(mount_point):
                    rows.append((len(str(mount_point)), index, post[0]))
        if not rows:
            return None
        return max(rows)[2]
    except (OSError, ValueError):
        return None


def _check_real_directory(path: Path, label: str) -> os.stat_result:
    try:
        metadata = path.lstat()
        if not stat.S_ISDIR(metadata.st_mode) or path.resolve(strict=True) != path:
            raise BrokerError("unavailable", f"{label} must be a real directory without symlinks")
        return metadata
    except FileNotFoundError as exc:
        raise BrokerError("unavailable", f"{label} does not exist") from exc
    except OSError as exc:
        raise BrokerError("unavailable", f"Cannot inspect {label}") from exc


def _check_real_file(path: Path, label: str) -> os.stat_result:
    try:
        metadata = path.lstat()
        if not stat.S_ISREG(metadata.st_mode) or path.resolve(strict=True) != path:
            raise BrokerError("unavailable", f"{label} must be a regular file without symlinks")
        return metadata
    except FileNotFoundError as exc:
        raise BrokerError("unavailable", f"{label} does not exist") from exc
    except OSError as exc:
        raise BrokerError("unavailable", f"Cannot inspect {label}") from exc


def _open_local_regular(path: Path, label: str, limit: int) -> bytes:
    _check_real_file(path, label)
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    try:
        descriptor = os.open(path, flags)
        try:
            metadata = os.fstat(descriptor)
            if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > limit:
                raise BrokerError("unavailable", f"{label} is not a bounded regular file")
            with os.fdopen(descriptor, "rb", closefd=False) as handle:
                raw = handle.read(limit + 1)
            if len(raw) > limit:
                raise BrokerError("unavailable", f"{label} exceeds the size limit")
            return raw
        finally:
            os.close(descriptor)
    except BrokerError:
        raise
    except OSError as exc:
        raise BrokerError("unavailable", f"Cannot read {label}") from exc


def _safe_relative(value: Any, label: str) -> PurePosixPath:
    if not isinstance(value, str) or not value or "\\" in value or "\x00" in value:
        raise BrokerError("invalid_archive", f"Invalid {label}")
    if value.startswith("/"):
        raise BrokerError("invalid_archive", f"Absolute {label} is not allowed")
    parts = value.split("/")
    if any(part in ("", ".", "..") for part in parts):
        raise BrokerError("invalid_archive", f"Unsafe {label}")
    path = PurePosixPath(value)
    if path.as_posix() != value:
        raise BrokerError("invalid_archive", f"Non-canonical {label}")
    return path


def _timestamp(value: Any, label: str) -> dt.datetime:
    if not isinstance(value, str) or not value:
        raise BrokerError("invalid_archive", f"Invalid {label}")
    try:
        parsed = dt.datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError as exc:
        raise BrokerError("invalid_archive", f"Invalid {label}") from exc
    if parsed.utcoffset() is None:
        raise BrokerError("invalid_archive", f"{label} must include a timezone")
    return parsed


def _same_instant(first: Any, second: Any) -> bool:
    try:
        return _timestamp(first, "timestamp") == _timestamp(second, "timestamp")
    except BrokerError:
        return False


def _read_catalog(storage_root: Path) -> dict[str, ArchiveRecord]:
    raw = _open_local_regular(
        storage_root / CATALOG_NAME, "archived-results catalog", MAX_CATALOG_BYTES
    )
    try:
        document = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise BrokerError("unavailable", "The archived-results catalog is invalid JSON") from exc
    if not isinstance(document, dict) or document.get("schema") != CATALOG_SCHEMA:
        raise BrokerError("unavailable", "The archived-results catalog has an unsupported schema")
    rows = document.get("results")
    if not isinstance(rows, dict) or len(rows) > 10_000:
        raise BrokerError("unavailable", "The archived-results catalog has invalid results")

    selected: dict[str, ArchiveRecord] = {}
    for key, row in rows.items():
        if not isinstance(row, dict):
            raise BrokerError("unavailable", "The archived-results catalog contains an invalid row")
        if row.get("status") != "local_copy_removed" or row.get("restore_verified") is not True:
            continue
        if not isinstance(key, str) or not SHA256_RE.fullmatch(key):
            raise BrokerError("unavailable", "The archived-results catalog contains an invalid archive key")
        run_id = row.get("run_id")
        source_folder = row.get("source_folder")
        completed_at = row.get("completed_at")
        archive_bytes = row.get("archive_bytes")
        archive_path = row.get("archive_relative_path")
        archive_sha = row.get("archive_sha256")
        manifest_sha = row.get("manifest_sha256")
        prefix = row.get("original_prefix")
        if (not isinstance(run_id, str) or not run_id
                or not isinstance(source_folder, str) or not source_folder
                or not isinstance(completed_at, str) or not completed_at
                or isinstance(archive_bytes, bool) or not isinstance(archive_bytes, int)
                or archive_bytes <= 0
                or not isinstance(archive_sha, str) or not SHA256_RE.fullmatch(archive_sha)
                or not isinstance(manifest_sha, str) or not SHA256_RE.fullmatch(manifest_sha)):
            raise BrokerError("unavailable", "The archived-results catalog contains incomplete identity fields")
        _timestamp(completed_at, "catalog completion time")
        relative_archive = _safe_relative(archive_path, "archive path")
        if relative_archive.name != "result.tar":
            raise BrokerError("unavailable", "The catalog archive path must name result.tar")
        original_prefix = _safe_relative(prefix, "original prefix")
        selected[key] = ArchiveRecord(
            key=key,
            run_id=run_id,
            source_folder=source_folder,
            completed_at=completed_at,
            archive_bytes=archive_bytes,
            archive_relative_path=relative_archive.as_posix(),
            archive_sha256=archive_sha,
            manifest_sha256=manifest_sha,
            original_prefix=original_prefix.as_posix(),
        )
    return selected


def _open_directory_at(parent_fd: int, name: str) -> int:
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(name, flags, dir_fd=parent_fd)
    if not stat.S_ISDIR(os.fstat(descriptor).st_mode):
        os.close(descriptor)
        raise BrokerError("invalid_archive", "Archive path contains a non-directory component")
    return descriptor


def _open_file_at(root_fd: int, relative: str, limit: int | None = None) -> tuple[int, os.stat_result]:
    path = _safe_relative(relative, "archive member path")
    current = os.dup(root_fd)
    try:
        for component in path.parts[:-1]:
            next_fd = _open_directory_at(current, component)
            os.close(current)
            current = next_fd
        flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
        descriptor = os.open(path.parts[-1], flags, dir_fd=current)
    except BrokerError:
        raise
    except OSError as exc:
        raise BrokerError("unavailable", "An archive file or directory is unavailable") from exc
    finally:
        os.close(current)
    metadata = os.fstat(descriptor)
    if not stat.S_ISREG(metadata.st_mode):
        os.close(descriptor)
        raise BrokerError("invalid_archive", "An archive sidecar or TAR is not a regular file")
    if limit is not None and metadata.st_size > limit:
        os.close(descriptor)
        raise BrokerError("invalid_archive", "An archive sidecar exceeds its size limit")
    return descriptor, metadata


def _read_file_at(root_fd: int, relative: str, limit: int) -> bytes:
    descriptor, metadata = _open_file_at(root_fd, relative, limit)
    try:
        with os.fdopen(descriptor, "rb", closefd=False) as handle:
            data = handle.read(limit + 1)
        if len(data) > limit or len(data) != metadata.st_size:
            raise BrokerError("invalid_archive", "An archive sidecar changed while being read")
        return data
    finally:
        os.close(descriptor)


class _HashingReader:
    def __init__(self, handle):
        self.handle = handle
        self.digest = hashlib.sha256()
        self.byte_count = 0

    def read(self, size: int = -1) -> bytes:
        chunk = self.handle.read(size)
        self.digest.update(chunk)
        self.byte_count += len(chunk)
        return chunk

    def drain(self) -> None:
        while self.read(COPY_CHUNK):
            pass

    def close(self) -> None:
        # tarfile must not close the descriptor owned by the broker.
        return None


def _decode_json(raw: bytes, label: str) -> dict[str, Any]:
    try:
        value = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise BrokerError("invalid_archive", f"{label} is not valid UTF-8 JSON") from exc
    if not isinstance(value, dict):
        raise BrokerError("invalid_archive", f"{label} must be a JSON object")
    return value


def _validate_sidecars(root_fd: int, record: ArchiveRecord) -> None:
    tar_path = PurePosixPath(record.archive_relative_path)
    parent = tar_path.parent
    receipt_path = (parent / "archive.json").as_posix()
    sums_path = (parent / "SHA256SUMS").as_posix()
    receipt = _decode_json(_read_file_at(root_fd, receipt_path, MAX_RECEIPT_BYTES), "Archive receipt")
    if (receipt.get("key") != record.key
            or receipt.get("source_folder") != record.source_folder
            or receipt.get("run_id") != record.run_id
            or not _same_instant(receipt.get("finished_at"), record.completed_at)
            or receipt.get("manifest_sha256") != record.manifest_sha256
            or receipt.get("archive_sha256") != record.archive_sha256
            or receipt.get("archive_bytes") != record.archive_bytes):
        raise BrokerError("invalid_archive", "Archive receipt does not match the current catalog")
    expected = f"{record.archive_sha256}  result.tar\n".encode("ascii")
    if _read_file_at(root_fd, sums_path, 4096) != expected:
        raise BrokerError("invalid_archive", "Archive SHA256SUMS does not match the current catalog")


def _member_name(member: tarfile.TarInfo) -> tuple[str, str]:
    raw_name = member.name
    if not isinstance(raw_name, str) or not raw_name or "\x00" in raw_name or "\\" in raw_name:
        raise BrokerError("invalid_archive", "TAR contains an invalid member name")
    is_directory = member.type == tarfile.DIRTYPE
    canonical = raw_name[:-1] if is_directory and raw_name.endswith("/") else raw_name
    safe = _safe_relative(canonical, "TAR member path")
    if member.type not in (tarfile.DIRTYPE, tarfile.REGTYPE, tarfile.AREGTYPE):
        raise BrokerError("invalid_archive", "TAR contains a link or special file")
    if is_directory and member.size != 0:
        raise BrokerError("invalid_archive", "TAR directory has a nonzero payload")
    if not is_directory and member.size < 0:
        raise BrokerError("invalid_archive", "TAR contains an invalid file size")
    return safe.as_posix(), "directory" if is_directory else "file"


def _ensure_stage_directory(stage: Path, relative_parts: tuple[str, ...]) -> Path:
    current = stage
    for part in relative_parts:
        current = current / part
        try:
            metadata = current.lstat()
        except FileNotFoundError:
            current.mkdir(mode=0o700)
            continue
        if not stat.S_ISDIR(metadata.st_mode):
            raise BrokerError("invalid_archive", "TAR member collides with a non-directory")
    return current


def _write_member(stage: Path, relative: str, source, size: int) -> tuple[str, int]:
    path = _safe_relative(relative, "TAR member path")
    target = stage.joinpath(*path.parts)
    _ensure_stage_directory(stage, path.parts[:-1])
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(target, flags, 0o600)
    digest = hashlib.sha256()
    remaining = size
    try:
        with os.fdopen(descriptor, "wb", closefd=False) as output:
            while remaining:
                chunk = source.read(min(COPY_CHUNK, remaining))
                if not chunk:
                    raise BrokerError("invalid_archive", "TAR member ended before its declared size")
                output.write(chunk)
                digest.update(chunk)
                remaining -= len(chunk)
            output.flush()
            os.fsync(output.fileno())
    finally:
        os.close(descriptor)
    return digest.hexdigest(), size


def _canonical_tree_digest(entries: list[dict[str, Any]]) -> str:
    raw = json.dumps(entries, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    return hashlib.sha256(raw).hexdigest()


def _scan_local_tree(root: Path) -> str:
    rows: list[dict[str, Any]] = []
    stack = [root]
    while stack:
        directory = stack.pop()
        try:
            children = sorted(os.scandir(directory), key=lambda entry: entry.name)
        except OSError as exc:
            raise BrokerError("invalid_archive", "The existing local restore cannot be inspected") from exc
        for child in children:
            if directory == root and child.name == RESTORE_MARKER:
                continue
            path = Path(child.path)
            try:
                metadata = child.stat(follow_symlinks=False)
            except OSError as exc:
                raise BrokerError("invalid_archive", "The existing local restore changed during inspection") from exc
            relative = path.relative_to(root).as_posix()
            if stat.S_ISDIR(metadata.st_mode):
                rows.append({"path": relative, "kind": "directory", "size": 0, "sha256": None})
                stack.append(path)
            elif stat.S_ISREG(metadata.st_mode):
                digest = hashlib.sha256()
                descriptor = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
                try:
                    if not stat.S_ISREG(os.fstat(descriptor).st_mode):
                        raise BrokerError("invalid_archive", "The existing local restore contains a special file")
                    with os.fdopen(descriptor, "rb", closefd=False) as handle:
                        while chunk := handle.read(COPY_CHUNK):
                            digest.update(chunk)
                finally:
                    os.close(descriptor)
                rows.append({"path": relative, "kind": "file", "size": metadata.st_size,
                             "sha256": digest.hexdigest()})
            else:
                raise BrokerError("invalid_archive", "The existing local restore contains a link or special file")
    rows.sort(key=lambda row: row["path"])
    return _canonical_tree_digest(rows)


def _check_member_outputs(
    manifest: dict[str, Any], prefix: str, members: dict[str, tuple[str, int, str | None]]
) -> None:
    outputs = manifest.get("outputs")
    if not isinstance(outputs, list):
        raise BrokerError("invalid_archive", "Terminal run manifest has no output list")
    published = [item for item in outputs if isinstance(item, dict) and item.get("kind") != "storage_receipt"]
    if not published:
        raise BrokerError("invalid_archive", "Terminal run manifest has no published output")
    for output in outputs:
        if not isinstance(output, dict):
            raise BrokerError("invalid_archive", "Terminal run manifest has an invalid output")
        path = _safe_relative(output.get("path"), "run output path")
        expected = (PurePosixPath(prefix) / path).as_posix()
        if expected not in members:
            raise BrokerError("invalid_archive", "A terminal run output is missing from the TAR")


def _validate_terminal_manifest(raw: bytes, record: ArchiveRecord,
                                members: dict[str, tuple[str, int, str | None]]) -> None:
    if len(raw) > MAX_MANIFEST_BYTES:
        raise BrokerError("invalid_archive", "Terminal run manifest exceeds the size limit")
    if hashlib.sha256(raw).hexdigest() != record.manifest_sha256:
        raise BrokerError("invalid_archive", "Terminal run manifest SHA-256 differs from the catalog")
    manifest = _decode_json(raw, "Terminal run manifest")
    if (manifest.get("schema") != RUN_SCHEMA or manifest.get("status") != "completed"
            or manifest.get("run_id") != record.run_id
            or not isinstance(manifest.get("source"), dict)
            or manifest.get("exit_code") not in (0, None)
            or manifest.get("error")):
        raise BrokerError("invalid_archive", "Terminal run manifest identity or completion state is invalid")
    if not _same_instant(manifest.get("finished_at"), record.completed_at):
        raise BrokerError("invalid_archive", "Terminal run completion time differs from the catalog")
    _timestamp(manifest.get("finished_at"), "terminal run completion time")
    _check_member_outputs(manifest, record.original_prefix, members)


def _extract_archive(tar_handle: _HashingReader, stage: Path, record: ArchiveRecord) -> str:
    seen: set[str] = set()
    nodes: dict[str, str] = {}
    members: dict[str, tuple[str, int, str | None]] = {}
    identity_rows: dict[str, dict[str, Any]] = {}
    terminal_name = f"{record.original_prefix}/fullmag-run.json"
    terminal_raw: bytes | None = None
    total_bytes = 0

    try:
        with tarfile.open(fileobj=tar_handle, mode="r|") as archive:
            for index, member in enumerate(archive):
                if index >= MAX_MEMBERS:
                    raise BrokerError("invalid_archive", "TAR contains too many members")
                relative, kind = _member_name(member)
                if relative in seen:
                    raise BrokerError("invalid_archive", "TAR contains duplicate member paths")
                seen.add(relative)
                path = _safe_relative(relative, "TAR member path")
                for count in range(1, len(path.parts)):
                    parent = PurePosixPath(*path.parts[:count]).as_posix()
                    existing = nodes.get(parent)
                    if existing == "file":
                        raise BrokerError("invalid_archive", "TAR member descends through a file")
                    nodes[parent] = "directory"
                    identity_rows[parent] = {
                        "path": parent, "kind": "directory", "size": 0, "sha256": None
                    }
                    _ensure_stage_directory(stage, tuple(path.parts[:count]))
                existing = nodes.get(relative)
                if existing is not None and existing != kind:
                    raise BrokerError("invalid_archive", "TAR member collides with another path type")
                if kind == "directory":
                    _ensure_stage_directory(stage, path.parts)
                    nodes[relative] = "directory"
                    members[relative] = ("directory", 0, None)
                    identity_rows.setdefault(
                        relative, {"path": relative, "kind": "directory", "size": 0, "sha256": None}
                    )
                    continue
                total_bytes += member.size
                if total_bytes > record.archive_bytes:
                    raise BrokerError("invalid_archive", "TAR expands beyond its archived size")
                if member.name == terminal_name and member.size > MAX_MANIFEST_BYTES:
                    raise BrokerError("invalid_archive", "Terminal run manifest exceeds the size limit")
                source = archive.extractfile(member)
                if source is None:
                    raise BrokerError("invalid_archive", "TAR regular file has no readable payload")
                digest, size = _write_member(stage, relative, source, member.size)
                nodes[relative] = "file"
                members[relative] = ("file", size, digest)
                identity_rows[relative] = {
                    "path": relative, "kind": "file", "size": size, "sha256": digest
                }
                if relative == terminal_name:
                    target = stage.joinpath(*path.parts)
                    terminal_raw = target.read_bytes()
    except BrokerError:
        raise
    except (OSError, tarfile.TarError, EOFError) as exc:
        raise BrokerError("invalid_archive", "TAR structure or payload is invalid") from exc

    tar_handle.drain()
    if (tar_handle.byte_count != record.archive_bytes
            or tar_handle.digest.hexdigest() != record.archive_sha256):
        raise BrokerError("invalid_archive", "TAR bytes or SHA-256 differ from the current catalog")
    if terminal_raw is None:
        raise BrokerError("invalid_archive", "TAR is missing the terminal run manifest")
    if members.get(record.original_prefix, (None,))[0] != "directory":
        raise BrokerError("invalid_archive", "TAR is missing the original result directory")
    _validate_terminal_manifest(terminal_raw, record, members)
    ordered_rows = sorted(identity_rows.values(), key=lambda row: row["path"])
    return _canonical_tree_digest(ordered_rows)


def _make_backend_readable(root: Path, group_id: int) -> None:
    paths = [root]
    for directory, subdirectories, files in os.walk(root, followlinks=False):
        base = Path(directory)
        for name in subdirectories + files:
            paths.append(base / name)
    for path in reversed(paths):
        metadata = path.lstat()
        if not (stat.S_ISDIR(metadata.st_mode) or stat.S_ISREG(metadata.st_mode)):
            raise BrokerError("invalid_archive", "Staged restore contains a link or special file")
        try:
            os.chown(path, -1, group_id, follow_symlinks=False)
            os.chmod(path, 0o750 if stat.S_ISDIR(metadata.st_mode) else 0o640,
                     follow_symlinks=False)
        except OSError as exc:
            raise BrokerError("unavailable", "Cannot grant the backend its workspace group access") from exc
        if stat.S_ISDIR(metadata.st_mode):
            descriptor = os.open(path, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0))
            try:
                os.fsync(descriptor)
            finally:
                os.close(descriptor)


def _rename_noreplace(source: Path, destination: Path) -> None:
    libc = ctypes.CDLL(None, use_errno=True)
    function = getattr(libc, "renameat2", None)
    if function is None:
        raise BrokerError("unavailable", "Atomic no-overwrite publication is unavailable on this host")
    function.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
    function.restype = ctypes.c_int
    result = function(-100, os.fsencode(source), -100, os.fsencode(destination), 1)
    if result != 0:
        code = ctypes.get_errno()
        if code == errno.EEXIST:
            raise BrokerError("invalid_archive", "A local restore already occupies this archive key")
        if code in (errno.ENOSYS, errno.EINVAL, errno.EOPNOTSUPP):
            raise BrokerError("unavailable", "Atomic no-overwrite publication is unavailable on this host")
        raise OSError(code, os.strerror(code), os.fspath(destination))


def _remove_owned_socket(path: Path, expected: tuple[int, int, int] | None = None) -> None:
    try:
        metadata = path.lstat()
    except FileNotFoundError:
        return
    if not stat.S_ISSOCK(metadata.st_mode) or metadata.st_uid != os.geteuid():
        return
    if expected is not None and (metadata.st_dev, metadata.st_ino, metadata.st_uid) != expected:
        return
    path.unlink()


def _prepare_socket(workspace: Path) -> tuple[socket.socket, tuple[int, int, int]]:
    os.chdir(workspace)
    absolute_socket = workspace / SOCKET_NAME
    try:
        metadata = absolute_socket.lstat()
    except FileNotFoundError:
        metadata = None
    if metadata is not None:
        if not stat.S_ISSOCK(metadata.st_mode) or metadata.st_uid != os.geteuid():
            raise BrokerError("unavailable", "Refusing to replace a non-owned or non-socket broker path")
        probe = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        probe.settimeout(2)
        connected = False
        try:
            probe.connect(SOCKET_NAME)
            connected = True
            probe.sendall(b"{}\n")
            try:
                probe.recv(1024)
            except socket.timeout:
                pass
            raise BrokerError("busy", "An archive broker is already listening in this workspace")
        except BrokerError:
            raise
        except OSError as exc:
            if connected or exc.errno not in (errno.ECONNREFUSED, errno.ENOENT, errno.ECONNRESET):
                kind = "busy" if connected else "unavailable"
                message = ("An archive broker is already listening" if connected
                           else "Cannot safely inspect the existing broker socket")
                raise BrokerError(kind, message) from exc
        finally:
            probe.close()
        _remove_owned_socket(absolute_socket, (metadata.st_dev, metadata.st_ino, metadata.st_uid))

    previous = os.umask(0o117)
    listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        os.chdir(workspace)
        listener.bind(SOCKET_NAME)
    except OSError as exc:
        listener.close()
        raise BrokerError("unavailable", "Cannot bind the workspace archive socket") from exc
    finally:
        os.umask(previous)
    try:
        group_id = workspace.stat().st_gid
        os.chown(SOCKET_NAME, -1, group_id)
        os.chmod(SOCKET_NAME, 0o660)
        listener.listen(32)
        listener.settimeout(0.5)
        bound = absolute_socket.lstat()
        return listener, (bound.st_dev, bound.st_ino, bound.st_uid)
    except OSError as exc:
        listener.close()
        _remove_owned_socket(absolute_socket)
        raise BrokerError("unavailable", "Cannot set safe broker socket permissions") from exc


def _workspace_layout(storage_root: Path, workspace_root: Path) -> tuple[os.stat_result, os.stat_result]:
    storage = _check_real_directory(storage_root, "Storage root")
    user_data = _check_real_directory(storage_root / "user-data", "Storage user-data root")
    workspace = _check_real_directory(workspace_root, "Compose workspace root")
    if workspace_root.parent != storage_root / "user-data":
        raise BrokerError("unavailable", "Workspace root must be one exact group directory inside storage/user-data")
    if not WORKSPACE_RE.fullmatch(workspace_root.name):
        raise BrokerError("unavailable", "Workspace root is not a Fullmag Compose group directory")
    if workspace.st_dev != user_data.st_dev:
        raise BrokerError("unavailable", "Workspace root is not on the user-data filesystem")
    if _mount_filesystem(storage_root / "user-data") not in LOCAL_FILESYSTEMS:
        raise BrokerError("unavailable", "Workspace user-data must be on local ext4, xfs, or btrfs")
    mode = stat.S_IMODE(workspace.st_mode)
    if mode & 0o007 or mode & 0o050 != 0o050:
        raise BrokerError("unavailable", "Workspace root must restrict world access and grant its group traversal")
    return storage, workspace


class ResultArchiveBroker:
    def __init__(self, storage_root: Path, archive_root: Path, workspace_root: Path):
        self.storage_root = _absolute(storage_root)
        self.archive_root = _absolute(archive_root)
        self.workspace_root = _absolute(workspace_root)
        _, self.workspace_stat = _workspace_layout(self.storage_root, self.workspace_root)
        self.group_id = self.workspace_stat.st_gid
        self._restore_lock = threading.Lock()
        _read_catalog(self.storage_root)

    def list_entries(self) -> list[dict[str, Any]]:
        records = _read_catalog(self.storage_root)
        output = []
        for record in records.values():
            restored = self._verified_local_path(record, strict=False)
            output.append({
                "id": record.key,
                "run_id": record.run_id,
                "name": PurePosixPath(record.original_prefix).name,
                "source_folder": record.source_folder,
                "completed_at": record.completed_at,
                "archive_bytes": record.archive_bytes,
                "restored_path": restored,
            })
        return output

    def handle(self, request: Any) -> dict[str, Any]:
        if not isinstance(request, dict) or not isinstance(request.get("op"), str):
            raise BrokerError("internal", "Request must be a JSON object with an operation")
        if request["op"] == "list" and set(request) == {"op"}:
            return {"ok": True, "entries": self.list_entries()}
        if request["op"] == "restore" and set(request) == {"op", "id"}:
            key = request.get("id")
            if not isinstance(key, str) or not SHA256_RE.fullmatch(key):
                raise BrokerError("not_found", "Archive key was not found")
            return {"ok": True, "path": self.restore(key)}
        raise BrokerError("internal", "Request does not match the broker protocol")

    def _restore_root(self, create: bool) -> Path | None:
        root = self.workspace_root / RESTORE_DIR_NAME
        try:
            metadata = root.lstat()
        except FileNotFoundError:
            if not create:
                return None
            try:
                root.mkdir(mode=0o750)
                os.chown(root, -1, self.group_id)
                os.chmod(root, 0o750)
                metadata = root.lstat()
            except OSError as exc:
                raise BrokerError("unavailable", "Cannot create local archive restore storage") from exc
        except OSError as exc:
            raise BrokerError("unavailable", "Cannot inspect local archive restore storage") from exc
        if not stat.S_ISDIR(metadata.st_mode) or root.resolve(strict=True) != root:
            raise BrokerError("invalid_archive", "Local archive restore storage is not a real directory")
        if metadata.st_dev != self.workspace_stat.st_dev:
            raise BrokerError("unavailable", "Local restores must remain on the workspace filesystem")
        mode = stat.S_IMODE(metadata.st_mode)
        if mode & 0o007 or mode & 0o050 != 0o050:
            raise BrokerError("unavailable", "Local restore storage must grant only its workspace group access")
        return root

    def _read_marker(self, root: Path, record: ArchiveRecord) -> dict[str, Any] | None:
        marker = root / record.key / RESTORE_MARKER
        try:
            raw = _open_local_regular(marker, "local restore marker", MAX_RECEIPT_BYTES)
        except BrokerError as exc:
            if "does not exist" in exc.message:
                return None
            return None
        try:
            document = _decode_json(raw, "Local restore marker")
        except BrokerError:
            return None
        if (document.get("schema") != RESTORE_SCHEMA
                or document.get("id") != record.key
                or document.get("identity_sha256") != record.identity_sha256
                or document.get("tree_sha256") is None
                or document.get("restored_path") != f"{RESTORE_DIR_NAME}/{record.key}/{record.original_prefix}"):
            return None
        return document

    def _verify_local_manifest(self, root: Path, record: ArchiveRecord, marker: dict[str, Any]) -> bool:
        final = root / record.key
        try:
            final_stat = final.lstat()
            if not stat.S_ISDIR(final_stat.st_mode) or final.resolve(strict=True) != final:
                return False
            output_root = final.joinpath(*PurePosixPath(record.original_prefix).parts)
            output_stat = output_root.lstat()
            if not stat.S_ISDIR(output_stat.st_mode) or output_root.resolve(strict=True) != output_root:
                return False
            manifest_path = output_root / "fullmag-run.json"
            raw = _open_local_regular(manifest_path, "restored run manifest", MAX_MANIFEST_BYTES)
            if hashlib.sha256(raw).hexdigest() != record.manifest_sha256:
                return False
            manifest = _decode_json(raw, "Restored run manifest")
            if (manifest.get("schema") != RUN_SCHEMA or manifest.get("status") != "completed"
                    or manifest.get("run_id") != record.run_id
                    or not _same_instant(manifest.get("finished_at"), record.completed_at)):
                return False
            return True
        except (OSError, BrokerError, ValueError):
            return False

    def _verified_local_path(self, record: ArchiveRecord, strict: bool) -> str | None:
        root = self._restore_root(create=False)
        if root is None:
            return None
        final = root / record.key
        try:
            exists = final.exists() or final.is_symlink()
        except OSError:
            exists = True
        if not exists:
            return None
        marker = self._read_marker(root, record)
        if marker is None or not self._verify_local_manifest(root, record, marker):
            if strict:
                raise BrokerError("invalid_archive", "A local restore conflicts with the current archive identity")
            return None
        if strict and _scan_local_tree(final) != marker.get("tree_sha256"):
            raise BrokerError("invalid_archive", "A local restore no longer matches its verified identity")
        return f"{RESTORE_DIR_NAME}/{record.key}/{record.original_prefix}"

    def _ensure_restore_root_lock(self) -> tuple[Path, int]:
        root = self._restore_root(create=True)
        assert root is not None
        lock_path = root / LOCK_NAME
        flags = os.O_CREAT | os.O_RDWR | getattr(os, "O_NOFOLLOW", 0)
        descriptor: int | None = None
        try:
            descriptor = os.open(lock_path, flags, 0o600)
            metadata = os.fstat(descriptor)
            if (not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != os.geteuid()
                    or stat.S_IMODE(metadata.st_mode) & 0o077):
                raise BrokerError("busy", "Local archive broker lock is not safely owned")
            fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return root, descriptor
        except BlockingIOError as exc:
            if descriptor is not None:
                os.close(descriptor)
            raise BrokerError("busy", "Another restore is already in progress") from exc
        except BrokerError:
            if descriptor is not None:
                os.close(descriptor)
            raise
        except OSError as exc:
            if descriptor is not None:
                os.close(descriptor)
            raise BrokerError("unavailable", "Cannot acquire the local archive restore lock") from exc

    def _check_remote_archive_root(self) -> tuple[int, Path]:
        try:
            if self.archive_root.resolve(strict=True) != self.archive_root:
                raise BrokerError("unavailable", "Archive root must not contain symlinks")
            archive_stat = self.archive_root.stat()
        except BrokerError:
            raise
        except OSError as exc:
            raise BrokerError("unavailable", "The result archive share is unavailable") from exc
        filesystem = _mount_filesystem(self.archive_root)
        if (filesystem not in REMOTE_FILESYSTEMS
                or archive_stat.st_dev == self.workspace_stat.st_dev):
            raise BrokerError("unavailable", "Result archive root is not a distinct remote filesystem")
        flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0)
        try:
            root_fd = os.open(self.archive_root, flags)
        except OSError as exc:
            raise BrokerError("unavailable", "Cannot open the result archive share") from exc
        if not stat.S_ISDIR(os.fstat(root_fd).st_mode):
            os.close(root_fd)
            raise BrokerError("unavailable", "Result archive root is not a directory")
        return root_fd, self.archive_root

    def restore(self, key: str) -> str:
        records = _read_catalog(self.storage_root)
        record = records.get(key)
        if record is None:
            raise BrokerError("not_found", "Archive key was not found")

        existing = self._verified_local_path(record, strict=True)
        if existing is not None:
            return existing
        if not self._restore_lock.acquire(blocking=False):
            raise BrokerError("busy", "Another restore is already in progress")
        try:
            existing = self._verified_local_path(record, strict=True)
            if existing is not None:
                return existing
            restore_root, lock_fd = self._ensure_restore_root_lock()
            try:
                existing = self._verified_local_path(record, strict=True)
                if existing is not None:
                    return existing
                return self._restore_locked(record, restore_root)
            finally:
                os.close(lock_fd)
        finally:
            self._restore_lock.release()

    def _restore_locked(self, record: ArchiveRecord, restore_root: Path) -> str:
        try:
            available = shutil.disk_usage(restore_root).free
        except OSError as exc:
            raise BrokerError("unavailable", "Cannot inspect local restore free space") from exc
        if record.archive_bytes > available:
            raise BrokerError("unavailable", "TAR is larger than the free local workspace space")
        root_fd, _ = self._check_remote_archive_root()
        stage: Path | None = None
        try:
            _validate_sidecars(root_fd, record)
            archive_fd, metadata = _open_file_at(root_fd, record.archive_relative_path)
            try:
                if metadata.st_size != record.archive_bytes:
                    raise BrokerError("invalid_archive", "TAR size differs from the current catalog")
                with os.fdopen(archive_fd, "rb", closefd=False) as archive_handle:
                    stage = Path(tempfile.mkdtemp(prefix=f".staging-{record.key}-", dir=restore_root))
                    os.chmod(stage, 0o700)
                    tree_sha = _extract_archive(_HashingReader(archive_handle), stage, record)
            finally:
                os.close(archive_fd)

            current = _read_catalog(self.storage_root).get(record.key)
            if current is None or current.identity_sha256 != record.identity_sha256:
                raise BrokerError("unavailable", "The local archive catalog changed during restore")

            marker = {
                "schema": RESTORE_SCHEMA,
                "id": record.key,
                "identity_sha256": record.identity_sha256,
                "tree_sha256": tree_sha,
                "restored_path": f"{RESTORE_DIR_NAME}/{record.key}/{record.original_prefix}",
                "archive_sha256": record.archive_sha256,
                "manifest_sha256": record.manifest_sha256,
                "archive_bytes": record.archive_bytes,
                "run_id": record.run_id,
                "source_folder": record.source_folder,
                "completed_at": record.completed_at,
                "original_prefix": record.original_prefix,
            }
            marker_path = stage / RESTORE_MARKER
            raw_marker = (json.dumps(marker, sort_keys=True, separators=(",", ":")) + "\n").encode("utf-8")
            descriptor = os.open(marker_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), 0o600)
            try:
                with os.fdopen(descriptor, "wb", closefd=False) as handle:
                    handle.write(raw_marker)
                    handle.flush()
                    os.fsync(handle.fileno())
            finally:
                os.close(descriptor)

            _make_backend_readable(stage, self.group_id)
            final = restore_root / record.key
            if final.exists() or final.is_symlink():
                raise BrokerError("invalid_archive", "A local restore already occupies this archive key")
            _rename_noreplace(stage, final)
            stage = None
            directory_fd = os.open(restore_root, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
            try:
                os.fsync(directory_fd)
            finally:
                os.close(directory_fd)
            path = self._verified_local_path(record, strict=True)
            if path is None:
                raise BrokerError("internal", "Published restore did not pass its local identity check")
            return path
        except BrokerError:
            raise
        except OSError as exc:
            raise BrokerError("unavailable", "Could not publish the verified local restore") from exc
        finally:
            os.close(root_fd)
            if stage is not None:
                shutil.rmtree(stage, ignore_errors=True)


def _error_response(error: BrokerError) -> dict[str, Any]:
    return {"ok": False, "kind": error.kind, "message": error.message}


def _serve_client(connection: socket.socket, broker: ResultArchiveBroker) -> None:
    try:
        connection.settimeout(15)
        reader = connection.makefile("rb")
        try:
            line = reader.readline(MAX_REQUEST_BYTES + 1)
        finally:
            reader.close()
        if not line or len(line) > MAX_REQUEST_BYTES or not line.endswith(b"\n"):
            response = _error_response(BrokerError("internal", "Request must be one bounded JSON line"))
        else:
            try:
                request = json.loads(line.decode("utf-8"))
                response = broker.handle(request)
            except BrokerError as exc:
                response = _error_response(exc)
            except (UnicodeDecodeError, json.JSONDecodeError):
                response = _error_response(BrokerError("internal", "Request is not valid UTF-8 JSON"))
            except Exception:
                response = _error_response(BrokerError("internal", "Archive broker request failed"))
        payload = (json.dumps(response, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8")
        connection.settimeout(30)
        connection.sendall(payload)
    except OSError:
        pass
    finally:
        connection.close()


def serve(broker: ResultArchiveBroker, stop_event: threading.Event) -> None:
    workspace = broker.workspace_root
    listener, socket_identity = _prepare_socket(workspace)
    absolute_socket = workspace / SOCKET_NAME
    active: set[threading.Thread] = set()
    active_lock = threading.Lock()
    try:
        while not stop_event.is_set():
            try:
                connection, _ = listener.accept()
            except socket.timeout:
                continue
            except OSError:
                if stop_event.is_set():
                    break
                raise
            with active_lock:
                if len(active) >= MAX_CLIENTS:
                    try:
                        connection.sendall(
                            (json.dumps(_error_response(BrokerError("busy", "Too many broker requests"))) + "\n").encode()
                        )
                    except OSError:
                        pass
                    connection.close()
                    continue

                def run_client(client: socket.socket = connection) -> None:
                    try:
                        _serve_client(client, broker)
                    finally:
                        with active_lock:
                            active.discard(threading.current_thread())

                worker = threading.Thread(target=run_client, daemon=False)
                active.add(worker)
                worker.start()
    finally:
        listener.close()
        _remove_owned_socket(absolute_socket, socket_identity)
        while True:
            with active_lock:
                workers = list(active)
            if not workers:
                break
            for worker in workers:
                worker.join()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--storage-root", type=Path, required=True)
    parser.add_argument("--archive-root", type=Path, required=True)
    parser.add_argument("--workspace-root", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        broker = ResultArchiveBroker(args.storage_root, args.archive_root, args.workspace_root)
        stop_event = threading.Event()

        def request_stop(_signum, _frame) -> None:
            stop_event.set()

        old_handlers = {}
        for signum in (signal.SIGTERM, signal.SIGINT):
            old_handlers[signum] = signal.signal(signum, request_stop)
        try:
            serve(broker, stop_event)
        finally:
            for signum, handler in old_handlers.items():
                signal.signal(signum, handler)
        return 0
    except BrokerError as exc:
        print(f"fullmag results archive broker: {exc.message}", file=sys.stderr)
        return 2
    except Exception as exc:
        print(f"fullmag results archive broker: {type(exc).__name__}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
