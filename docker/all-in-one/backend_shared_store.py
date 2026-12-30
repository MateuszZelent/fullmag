"""Content-addressed DEV packages shared by cooperating local Compose groups.

Only sealed regular artifact files are hardlinked. Receipts, candidates, Cargo
targets and runtime state remain private. All links use one volume-root mount:
Linux rejects hardlinks across bind-mount aliases even on the same filesystem.
"""
from __future__ import annotations

from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import tempfile
import time
import uuid

SCHEMA = "fullmag.shared-backend-package.v1"
ROOT = Path("/opt/fullmag/shared-backend")
HEX = re.compile(r"[a-f0-9]{64}")


class StoreError(RuntimeError):
    pass


class StoreBusy(StoreError):
    """A live claim, changed inventory or expired recheck prevents maintenance."""


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()


def key_for(identity):
    return hashlib.sha256(canonical({"schema": SCHEMA, "inputs": identity})).hexdigest()


def safe_path(path, *, directory=False):
    path = Path(path)
    if not path.is_absolute() or ".." in path.parts:
        raise StoreError("shared cache path must be absolute without traversal")
    for item in (*reversed(path.parents), path):
        metadata = item.lstat()
        if stat.S_ISLNK(metadata.st_mode):
            raise StoreError(f"shared cache path contains a link: {item}")
    metadata = path.lstat()
    if directory and not stat.S_ISDIR(metadata.st_mode):
        raise StoreError(f"shared cache path is not a directory: {path}")
    if not directory and not stat.S_ISREG(metadata.st_mode):
        raise StoreError(f"shared cache path is not a regular file: {path}")
    return metadata


def mkdir(path):
    safe_path(path.parent, directory=True)
    path.mkdir(mode=0o750, exist_ok=True)
    safe_path(path, directory=True)


def fsync_dir(path):
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


@contextmanager
def locked(path, *, exclusive=True, timeout=3600):
    safe_path(path.parent, directory=True)
    descriptor = os.open(path, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
    try:
        metadata = os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1:
            raise StoreError("shared cache lock is not one regular file")
        deadline = time.monotonic() + timeout
        while True:
            try:
                fcntl.flock(descriptor, (fcntl.LOCK_EX if exclusive else fcntl.LOCK_SH) | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() >= deadline:
                    raise StoreBusy("shared cache is busy; lock wait expired")
                time.sleep(min(0.2, max(0, deadline - time.monotonic())))
        yield
    finally:
        # Lock files are never removed: unlinking permits two distinct locks.
        os.close(descriptor)


def _relative(value):
    if not isinstance(value, str):
        raise StoreError("artifact path is not text")
    path = PurePosixPath(value)
    if (not value or path.is_absolute() or ".." in path.parts or "\\" in value
            or value != path.as_posix() or value in {".", "manifest.json"}):
        raise StoreError("artifact path escapes its package")
    return path


def _payload_identity(info):
    return (info.st_dev, info.st_ino, info.st_mode, info.st_uid, info.st_gid,
            info.st_size, info.st_mtime_ns)


def _links(info):
    return info.st_nlink, info.st_ctime_ns


def _sealed_mode(record):
    return 0o555 if record["mode"] == "100755" else 0o444


def _verify(path, record, *, sealed):
    before = safe_path(path)
    if (record.get("mode") not in {"100644", "100755"}
            or type(record.get("size")) is not int or record["size"] < 0
            or not isinstance(record.get("sha256"), str)
            or HEX.fullmatch(record["sha256"]) is None):
        raise StoreError("artifact record is malformed")
    if sealed and stat.S_IMODE(before.st_mode) != _sealed_mode(record):
        raise StoreError("shared artifact is writable or has unexpected permissions")
    if not sealed and (before.st_nlink != 1 or before.st_mode & 0o7000):
        raise StoreError("unsealed artifact must be private")
    if bool(before.st_mode & 0o111) != (record["mode"] == "100755"):
        raise StoreError("artifact execute mode differs")
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    try:
        # A restore or GC can change nlink/ctime on an already sealed file.
        # Require a full stable pass over the original fd before admission.
        identity = _payload_identity(before)
        if _payload_identity(os.fstat(descriptor)) != identity:
            raise StoreError("shared artifact was replaced before verification")
        for _ in range(3 if sealed else 1):
            os.lseek(descriptor, 0, os.SEEK_SET)
            digest = hashlib.sha256()
            for chunk in iter(lambda: os.read(descriptor, 1024 * 1024), b""):
                digest.update(chunk)
            named = safe_path(path)
            after = os.fstat(descriptor)
            if (identity != _payload_identity(after) or identity != _payload_identity(named)
                    or not after.st_nlink or after.st_size != record["size"]
                    or digest.hexdigest() != record["sha256"]):
                raise StoreError("shared artifact changed or failed its content hash")
            if _links(before) == _links(after) == _links(named):
                return after
            before = after
        raise StoreError("shared artifact link count or ctime did not stabilize")
    finally:
        os.close(descriptor)


def _seal_artifact(path, record):
    """Seal a fresh private file once. Never chmod a linked or sealed inode."""
    original = safe_path(path)
    writable = bool(original.st_mode & 0o222)
    verified = _verify(path, record, sealed=not writable)
    if _payload_identity(original) != _payload_identity(verified):
        raise StoreError("artifact changed before sealing")
    if not writable:
        return verified
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    try:
        current = os.fstat(descriptor)
        if (_payload_identity(current) != _payload_identity(verified)
                or _links(current) != _links(verified) or current.st_nlink != 1):
            raise StoreError("private artifact changed before sealing")
        os.fchmod(descriptor, _sealed_mode(record))
        os.fsync(descriptor)
        sealed = os.fstat(descriptor)
        expected = (current.st_dev, current.st_ino, stat.S_IFREG | _sealed_mode(record),
                    current.st_uid, current.st_gid, current.st_size, current.st_mtime_ns)
        if (_payload_identity(sealed) != expected or sealed.st_nlink != 1
                or _payload_identity(safe_path(path)) != _payload_identity(sealed)):
            raise StoreError("private artifact changed while sealing")
        return sealed
    finally:
        os.close(descriptor)


# The budget applies only to the non-destructive EX recheck. An individual
# filesystem call cannot be preempted safely. Never start a partial eviction
# just because a metadata comparison exceeded its admission budget.
GC_RECHECK_SECONDS = 2.0


def _gc_stamp(root, *, deadline=None):
    """Fingerprint every input to the verified inventory, without reading payload.

    Include ctime and link count even for sealed artifacts: a legitimate
    restore/retirement invalidates this GC pass, not the package itself.
    Ignore atime, which is changed by our own content verification.
    """
    stamp = {}

    def record(path, info):
        if deadline is not None and time.monotonic() >= deadline:
            raise StoreBusy("shared package metadata recheck exceeded its budget")
        stamp[path] = (info.st_dev, info.st_ino, info.st_mode, info.st_uid, info.st_gid,
                       info.st_nlink, info.st_size, info.st_mtime_ns, info.st_ctime_ns)

    lock = root / ".gc.lock"
    record(lock, safe_path(lock))
    record(root / "staging", safe_path(root / "staging", directory=True))
    pending = [root / "artifacts"]
    while pending:
        directory = pending.pop()
        record(directory, safe_path(directory, directory=True))
        with os.scandir(directory) as children:
            for child in children:
                path = Path(child.path)
                info = child.stat(follow_symlinks=False)
                record(path, info)
                if stat.S_ISDIR(info.st_mode):
                    pending.append(path)
                elif not stat.S_ISREG(info.st_mode):
                    raise StoreError("unsafe shared package inventory; retained")
    return stamp


class Store:
    def __init__(self, root=ROOT):
        self.root = Path(root)
        safe_path(self.root, directory=True)
        for name in ("artifacts", "locks", "staging"):
            mkdir(self.root / name)

    @contextmanager
    def claim(self, identity, *, timeout=3600):
        key = key_for(identity)
        # GC cannot race a publisher or unlink an entry while it is linked.
        # Different build keys proceed concurrently; identical ones build once.
        with locked(self.root / ".gc.lock", exclusive=False, timeout=timeout):
            with locked(self.root / "locks" / key, timeout=timeout):
                yield Entry(self, key, identity)

    def private_alias(self, package, candidate, group):
        if not re.fullmatch(r"groups/[a-f0-9]{64}", group):
            raise StoreError("shared package group is not a cache unit")
        try:
            relative = candidate.relative_to(package)
        except ValueError as error:
            raise StoreError("candidate is outside the private package") from error
        target = self.root / group / relative
        first = safe_path(candidate, directory=True)
        second = safe_path(target, directory=True)
        if (first.st_dev, first.st_ino) != (second.st_dev, second.st_ino):
            raise StoreError("package and shared-volume aliases differ")
        return target

    def collect(self, *, max_entries=8, max_bytes=64 * 1024**3):
        if max_entries < 0 or max_bytes < 0:
            raise StoreError("cache limits must be nonnegative")
        lock = self.root / ".gc.lock"
        # Preserve early deferral for an already active build. Each section
        # opens a fresh descriptor on the same legacy lock, never an upgrade.
        with locked(lock, timeout=0):
            pass
        with locked(lock, exclusive=False, timeout=0):
            before = _gc_stamp(self.root)
            entries = []
            for path in (self.root / "artifacts").iterdir():
                if HEX.fullmatch(path.name) is None:
                    raise StoreError("unknown shared package entry; retained")
                manifest = Entry(self, path.name).read()
                if manifest is None:
                    raise StoreBusy("shared package disappeared during verification")
                entries.append((path.stat().st_mtime_ns, path, sum(r["size"] for r in manifest["receipt"]["artifacts"])))
            total = sum(item[2] for item in entries)
            entries.sort(key=lambda item: (item[0], item[1].name))
            evictions = []
            for index, (_, path, size) in enumerate(entries):
                if len(entries) - index <= max_entries and total <= max_bytes:
                    break
                retired = self.root / "staging" / ("evicted-" + path.name + "-" + uuid.uuid4().hex)
                evictions.append((path, retired))
                total -= size

        # A publisher may have appeared while SHA-256 verification was in
        # progress. Defer the whole batch before the first rename on any change.
        with locked(lock, timeout=0):
            deadline = time.monotonic() + GC_RECHECK_SECONDS
            try:
                after = _gc_stamp(self.root, deadline=deadline)
            except (FileNotFoundError, NotADirectoryError) as error:
                raise StoreBusy("shared package inventory changed; retry maintenance") from error
            if before != after or time.monotonic() >= deadline:
                raise StoreBusy("shared package inventory changed or recheck expired")
            # A ready candidate may be a hardlink to the cache payload.
            # Legacy publishers compare ctime during recovery, so keep EX
            # through the final unlink, not just the namespace detach.
            for path, retired in evictions:
                os.rename(path, retired)
                fsync_dir(path.parent)
                fsync_dir(retired.parent)
                info = safe_path(retired, directory=True)
                if (info.st_dev, info.st_ino) != before[path][:2]:
                    raise StoreError("retired package identity changed; retained")
                shutil.rmtree(retired)
                fsync_dir(retired.parent)
            retained = sorted(path.name for path in (self.root / "staging").iterdir())
        return {"schema": SCHEMA, "evicted": [path.name for path, _ in evictions],
                "cache_logical_bytes": total, "staging_retained": retained}


class Entry:
    def __init__(self, store, key, identity=None):
        if HEX.fullmatch(key) is None:
            raise StoreError("invalid shared package key")
        self.store, self.key, self.identity = store, key, identity
        self.path = store.root / "artifacts" / key

    def read(self):
        if not self.path.exists() and not self.path.is_symlink():
            return None
        safe_path(self.path, directory=True)
        manifest_path = self.path / "manifest.json"
        metadata = safe_path(manifest_path)
        if metadata.st_size > 8 * 1024**2 or metadata.st_nlink != 1:
            raise StoreError("invalid shared package manifest")
        value = json.loads(manifest_path.read_bytes())
        if (value.get("schema") != SCHEMA or value.get("key") != self.key
                or key_for(value.get("inputs")) != self.key
                or (self.identity is not None and value["inputs"] != self.identity)):
            raise StoreError("shared package identity differs")
        receipt = value.get("receipt")
        if not isinstance(receipt, dict) or receipt.get("state") != "succeeded":
            raise StoreError("shared package receipt is not successful")
        records = receipt.get("artifacts")
        if not isinstance(records, list) or not records:
            raise StoreError("shared package has no artifact inventory")
        expected = {"manifest.json"}
        for record in records:
            relative = _relative(record.get("path"))
            if str(relative) in expected:
                raise StoreError("duplicate shared artifact")
            expected.add(str(relative))
            _verify(self.path / relative, record, sealed=True)
        actual = set()
        expected_dirs = {str(p) for name in expected for p in PurePosixPath(name).parents if str(p) != "."}
        actual_dirs = set()
        for base, directories, files in os.walk(self.path, followlinks=False):
            for name in directories:
                item = Path(base) / name
                safe_path(item, directory=True)
                actual_dirs.add(item.relative_to(self.path).as_posix())
            for name in files:
                item = Path(base) / name
                safe_path(item)
                actual.add(item.relative_to(self.path).as_posix())
        if actual != expected or actual_dirs != expected_dirs:
            raise StoreError("shared package has an unrecorded inventory")
        return value

    def restore(self, candidate, manifest):
        safe_path(candidate, directory=True)
        created = []
        try:
            for record in manifest["receipt"]["artifacts"]:
                relative = _relative(record["path"])
                target = candidate / relative
                for parent in reversed(target.parents):
                    if parent != candidate and candidate in parent.parents:
                        mkdir(parent)
                # Both paths use the same volume-root mount, never aliases.
                os.link(self.path / relative, target, follow_symlinks=False)
                created.append(target)
            for directory in {path.parent for path in created}:
                fsync_dir(directory)
            fsync_dir(candidate)
        except Exception:
            for path in reversed(created):
                path.unlink()
            raise

    def publish(self, candidate, receipt):
        if self.read() is not None:
            raise StoreError("shared package already published")
        stage = Path(tempfile.mkdtemp(prefix=self.key + "-", dir=self.store.root / "staging"))
        try:
            for record in receipt["artifacts"]:
                relative = _relative(record["path"])
                source = candidate / relative
                sealed = _seal_artifact(source, record)
                target = stage / relative
                for parent in reversed(target.parents):
                    if parent != stage and stage in parent.parents:
                        mkdir(parent)
                os.link(source, target, follow_symlinks=False)
                descriptor = os.open(target, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
                try:
                    if (_payload_identity(os.fstat(descriptor)) != _payload_identity(sealed)
                            or _payload_identity(safe_path(source)) != _payload_identity(sealed)):
                        raise StoreError("sealed artifact changed while linking")
                    os.fsync(descriptor)
                finally:
                    os.close(descriptor)
            manifest = {"schema": SCHEMA, "key": self.key, "inputs": self.identity, "receipt": receipt}
            with (stage / "manifest.json").open("xb") as stream:
                stream.write(canonical(manifest))
                stream.flush()
                os.fsync(stream.fileno())
            for base, _, _ in os.walk(stage, topdown=False):
                fsync_dir(Path(base))
            os.rename(stage, self.path)
            fsync_dir(self.path.parent)
            fsync_dir(self.store.root / "staging")
        finally:
            if stage.exists():
                shutil.rmtree(stage)
