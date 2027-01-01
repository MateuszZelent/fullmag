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
import stat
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
    # Inspect the same prefixes from the root, without reconstructing
    # every parent Path or querying the final inode twice.
    item = ""
    for part in path.parts:
        item = os.path.join(item, part)
        metadata = os.lstat(item)
        if stat.S_ISLNK(metadata.st_mode):
            raise StoreError(f"shared cache path contains a link: {item}")
    if directory and not stat.S_ISDIR(metadata.st_mode):
        raise StoreError(f"shared cache path is not a directory: {path}")
    if not directory and not stat.S_ISREG(metadata.st_mode):
        raise StoreError(f"shared cache path is not a regular file: {path}")
    return metadata


def mkdir(path):
    safe_path(path.parent, directory=True)
    path.mkdir(mode=0o750, exist_ok=True)
    safe_path(path, directory=True)


def publish_record(directory, name, data):
    """Make only a complete, synced record visible, never replacing an existing one."""
    fd = os.open(".", os.O_TMPFILE | os.O_WRONLY, 0o600, dir_fd=directory)
    with os.fdopen(fd, "wb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(fd)
        os.link(f"/proc/self/fd/{fd}", name, dst_dir_fd=directory, follow_symlinks=True)
    os.fsync(directory)


def fsync_dir(path):
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


@contextmanager
def locked(path, *, exclusive=True, timeout=3600, existing_only=False):
    safe_path(path.parent, directory=True)
    flags = os.O_RDONLY | os.O_NONBLOCK if existing_only else os.O_RDWR | os.O_CREAT
    descriptor = os.open(path, flags | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
    try:
        metadata = os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1:
            raise StoreError("shared cache lock is not one regular file")
        deadline = time.monotonic() + timeout
        delay = 0.001
        while True:
            try:
                fcntl.flock(descriptor, (fcntl.LOCK_EX if exclusive else fcntl.LOCK_SH) | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() >= deadline:
                    raise StoreBusy("shared cache is busy; lock wait expired")
                # GC rechecks are usually shorter than a long build's polling interval.
                time.sleep(min(delay, max(0, deadline - time.monotonic())))
                delay = min(0.2, delay * 2)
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
GC_BATCH = 2
# Only autonomous reference-aware workers charge unshared payload blocks.
EXCLUSIVE_BUDGET = 16 * 1024**3
WARM_PUBLISHERS = 2
MAX_REFERENCES = 16
MAX_REFERENCE_BYTES = 64 * 1024**3


def _index(root):
    return root / "maintenance-v1" / "references"


def _publisher(manifest):
    return manifest["receipt"].get("operation") == "direct-compose-build" and manifest["receipt"].get("shared_package") == {
        "schema": SCHEMA, "key": manifest["key"], "inputs": manifest["inputs"], "reuse": "publisher"}


def _allocation(path, manifest, stamp):
    """External link counts are a scheduling hint, never permission to remove."""
    inodes = {}
    logical = 0
    for row in manifest["receipt"]["artifacts"]:
        target = path / _relative(row["path"])
        info = stamp.get(target)
        if info is None:
            raise StoreBusy("artifact inventory changed before planning")
        logical += info[6]
        count, _, _ = inodes.get(info[:2], (0, 0, 0))
        inodes[info[:2]] = (count + 1, info[5], info[9])
    pinned = all(links > count for count, links, _ in inodes.values())
    free = sum(blocks * 512 for count, links, blocks in inodes.values() if count == links)
    return logical, pinned, free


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
                       info.st_nlink, info.st_size, info.st_mtime_ns, info.st_ctime_ns, info.st_blocks)

    lock = root / ".gc.lock"
    record(lock, safe_path(lock))
    record(root / "staging", safe_path(root / "staging", directory=True))
    pending = [root / "artifacts"]
    if _index(root).exists() or _index(root).is_symlink():
        pending.append(_index(root))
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


_DETACH = "gc-detach-v1.json"
_DETACH_SCHEMA = "fullmag.shared-detach.v1"
_INTENT_LIMIT = 8 * 1024**2


def _intent_path(root):
    return _index(root).parent / _DETACH


def _detach_plan(item, retired, stamp):
    """Reuse the already verified manifest. Never hash a multi-GB ELF under EX."""
    path = item.path
    digests = {record["path"]: record["sha256"]
               for record in item.verified_manifest["receipt"]["artifacts"]}
    digests["manifest.json"] = item.manifest_digest
    entries = {}
    for target, info in stamp.items():
        if path not in target.parents:
            continue
        name = target.relative_to(path).as_posix()
        directory = stat.S_ISDIR(info[2])
        record = {"identity": list(info[:5]), "type": "directory" if directory else "file"}
        if not directory:
            if name not in digests:
                raise StoreError("unverified entry in GC detach inventory")
            record.update(size=info[6], mtime_ns=info[7], sha256=digests.pop(name),
                          ctime_ns=info[8] if info[2] & 0o222 and info[5] == 1 else None)
        entries[name] = record
    if digests:
        raise StoreError("incomplete GC detach inventory")
    intent = dict(schema=_DETACH_SCHEMA, directory_identity=list(stamp[path][:5]),
                  staging_identity=list(stamp[retired.parent][:5]), retired=retired.name, entries=entries)
    data = canonical(dict(intent=intent, sha256=hashlib.sha256(canonical(intent)).hexdigest()))
    if len(data) > _INTENT_LIMIT:
        raise StoreError("GC detach inventory exceeds the journal capacity")
    return intent, data


def _publish_detach(root, data):
    path = _intent_path(root)
    mkdir(path.parent)
    if path.exists() or path.is_symlink():
        raise StoreError("unfinished shared GC detach")
    temporary = path.with_suffix(".pending")
    with temporary.open("xb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())
    os.replace(temporary, path)
    fsync_dir(path.parent)


def _read_detach(root, *, pending=False):
    path = _intent_path(root)
    if pending:
        path = path.with_suffix(".pending")
    info = safe_path(path)
    if info.st_nlink != 1 or info.st_size > _INTENT_LIMIT or info.st_uid != os.geteuid():
        raise StoreError("unsafe shared GC detach journal")
    try:
        doc = json.loads(path.read_bytes())
    except ValueError as error:
        raise StoreError("incomplete GC detach journal") from error
    intent = doc.get("intent") if isinstance(doc, dict) else None
    if (not isinstance(intent, dict) or intent.get("schema") != _DETACH_SCHEMA
            or set(doc) != {"intent", "sha256"}
            or set(intent) != {"schema", "directory_identity", "staging_identity", "retired", "entries"}
            or doc.get("sha256") != hashlib.sha256(canonical(intent)).hexdigest()
            or not isinstance(intent.get("entries"), dict)
            or not re.fullmatch("evicted-[0-9a-f]{64}-[0-9a-f]{32}", str(intent.get("retired")))):
        raise StoreError("untrusted shared GC detach journal")
    return intent


def _purge_gc(root, intent, *, verify_only=False, verified_ctimes=None):
    # Reuse the same descriptor, mount and inode guards as group retirement.
    import backend_group_retirement as retirement
    folder = root / "staging"
    name = intent["retired"]
    with retirement._directory(folder) as parent:
        if retirement._identity(os.fstat(parent)) != intent["staging_identity"]:
            raise StoreError("GC staging directory changed")
        mount = retirement._mount(parent)
        if name in os.listdir(parent):
            with retirement._entry(parent, name, mount, directory=True) as child:
                if retirement._identity(os.fstat(child)) != intent["directory_identity"]:
                    raise StoreError("replaced GC detach directory")
                if verify_only:
                    entries, _ = retirement._inventory(child, mount)
                    if any(intent["entries"].get(k) != entry for k, entry in entries.items()):
                        raise StoreError("GC staging changed after interruption")
                    return
                retirement._remove(child, "", intent["entries"], mount, verified_ctimes=verified_ctimes)
                if not os.path.samestat(os.fstat(child), os.stat(name, dir_fd=parent, follow_symlinks=False)):
                    raise StoreError("GC detach directory changed before removal")
                os.rmdir(name, dir_fd=parent)
        if not verify_only:
            os.fsync(parent)
    if not verify_only:
        path = _intent_path(root)
        if _read_detach(root) != intent:
            raise StoreError("changed GC detach journal")
        path.unlink()
        fsync_dir(path.parent)


def _resume_pending(root, lock, path):
    # Before replace() the source may never have moved. Authenticate the
    # original source under SH. Discard only the redundant, unpublished intent.
    pending = path.with_suffix(".pending")
    with locked(lock, exclusive=False, timeout=0):
        intent = _read_detach(root, pending=True)
        if path.exists() or path.is_symlink() or any((root / "staging").iterdir()):
            raise StoreError("ambiguous pending detach")
        before = _gc_stamp(root)
        key = intent["retired"].split("-")[1]
        sources = [base / key for base in (root / "artifacts", _index(root))
                   if base / key in before and list(before[base / key][:5]) == intent["directory_identity"]]
        if len(sources) != 1:
            raise StoreError("pending detach source changed")
        item = Entry(Store(root, existing_only=True), key)
        item.path, = sources
        if not item.read() or _detach_plan(item, root / "staging" / intent["retired"], before)[0] != intent:
            raise StoreError("pending detach inventory changed")
    with locked(lock, timeout=0):
        if (path.exists() or path.is_symlink() or _read_detach(root, pending=True) != intent
                or any((root / "staging").iterdir())
                or _gc_stamp(root, deadline=time.monotonic() + GC_RECHECK_SECONDS) != before):
            raise StoreBusy("pending detach changed during recheck")
        pending.unlink()
        fsync_dir(path.parent)


def _resume_gc(root, lock, preview):
    path = _intent_path(root)
    pending = path.with_suffix(".pending")
    if pending.exists() or pending.is_symlink():
        if preview:
            raise StoreBusy("pending GC journal requires managed replay")
        _resume_pending(root, lock, path)
    if not path.exists() and not path.is_symlink():
        return
    if preview:
        raise StoreBusy("unfinished GC detach requires managed replay")
    with locked(lock, exclusive=False, timeout=0):
        intent = _read_detach(root)
        _purge_gc(root, intent, verify_only=True)
    with locked(lock, timeout=0):
        if _read_detach(root) != intent:
            raise StoreBusy("GC detach changed during recheck")
        _purge_gc(root, intent)


# Election is separate from .gc.lock. A leader never holds the exclusive
# publisher fence while hashing. The descriptor dies with the worker.
@contextmanager
def _gc_leader(root):
    path = root / "locks"
    expected = safe_path(path, directory=True)
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise StoreBusy("shared GC leader already active") from error
        if not os.path.samestat(expected, os.fstat(fd)):
            raise StoreError("shared GC coordinator changed")
        yield fd
    finally:
        os.close(fd)


def links_changed(root):
    """Release of group links can change reclaimability without any rename in artifacts."""
    directory = Path(root) / "locks"
    try:
        expected = safe_path(directory, directory=True)
    except FileNotFoundError:
        return  # A legacy store without a coordinator has no completed scan.
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        if not os.path.samestat(expected, os.fstat(fd)):
            raise StoreError("shared GC coordinator changed")
        # Use nanoseconds even on hosts with a coarse filesystem clock tick.
        os.utime(fd, ns=(expected.st_atime_ns, time.time_ns()))
        # Persist the generation before any linked payload can be removed.
        os.fsync(fd)
    finally:
        os.close(fd)


def _gc_pressure(root):
    space = os.statvfs(root)
    return space.f_bavail * space.f_frsize < 20 * 1024**3 or space.f_bavail * 10 <= space.f_blocks


def _directory_event(path):
    try:
        row = path.lstat()
    except FileNotFoundError:
        return None
    if not stat.S_ISDIR(row.st_mode):
        raise StoreError("invalid shared GC event directory")
    return row.st_dev, row.st_ino, row.st_nlink, row.st_mtime_ns, row.st_ctime_ns


class _GcEvent:
    """A bounded scheduling hint. It can only suppress an automatic scan, never authorize deletion."""

    def __init__(self, store, fd, entries, size, preview):
        self.root = store.root
        self.fd = fd
        self.preview = preview
        self.policy = (entries, size, store.reference_index, preview)
        if store.reference_index:
            self.policy += (EXCLUSIVE_BUDGET, WARM_PUBLISHERS)
        self.name = f"user.fullmag.gc-v1-{int(store.reference_index)}-{int(preview)}"
        self.links = os.fstat(fd).st_mtime_ns
        self.pressure = _gc_pressure(self.root)

    def digest(self):
        # Directory generation also sees publications by older producers.
        # The coordinator has checked the ancestry of root. Check the
        # optional intermediate directory before inspecting its child.
        index = _index(self.root)
        has_parent = _directory_event(index.parent) is not None
        inputs = [self.policy, self.pressure, self.links,
                  *(_directory_event(self.root / name) for name in ("artifacts", "staging")),
                  _directory_event(index) if has_parent else None]
        return hashlib.sha256(canonical(inputs)).hexdigest()

    def completed(self):
        try:
            raw = os.getxattr(self.fd, self.name)
        except OSError:
            return None
        # A missing, old, malformed or future marker only costs a fresh scan.
        if not re.fullmatch(rb"[0-9]{1,20}:[a-f0-9]{64}", raw):
            return None
        finished, digest = raw.split(b":")
        if (0 <= time.time_ns() - int(finished) < 86_400 * 10**9
                and digest == self.digest().encode()):
            return {"schema": SCHEMA, "state": "no-op", "gc_action": "coalesced",
                    "preview_only": self.preview, "evicted": [], "indexed": [], "released_references": []}
        return None

    def finish(self):
        # Do not absorb a concurrent release or pressure transition into
        # the completed generation. The next request must see that event.
        if (os.fstat(self.fd).st_mtime_ns != self.links
                or _gc_pressure(self.root) != self.pressure):
            return False
        marker = f"{time.time_ns()}:{self.digest()}".encode()
        try:
            # Atomic replacement, four fixed slots per physical store. No
            # metadata files in the manifest, staging or reference indexes.
            os.setxattr(self.fd, self.name, marker)
        except OSError:
            return False
        return True


class Store:
    def __init__(self, root=ROOT, *, existing_only=False, reference_index=True):
        self.root = Path(root)
        if type(reference_index) is not bool:
            raise StoreError("reference index mode must be explicit")
        self.reference_index = reference_index
        safe_path(self.root, directory=True)
        for name in ("artifacts", "locks", "staging"):
            if existing_only:
                safe_path(self.root / name, directory=True)
            else:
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

    def completed_automatic(self, *, max_entries, max_bytes, preview):
        """Read-only shortcut for an already validated local retry. Never replay here."""
        with _gc_leader(self.root) as fd, locked(self.root / ".gc.lock", timeout=0, existing_only=True):
            intent = _intent_path(self.root)
            if (any(p.exists() or p.is_symlink() for p in (intent, intent.with_suffix(".pending")))
                    or any((self.root / "staging").iterdir())):
                return None
            return _GcEvent(self, fd, max_entries, max_bytes, preview).completed()

    def collect(self, *, max_entries=8, max_bytes=64 * 1024**3, bounded=False, preview=False,
                automatic=False):
        if automatic and not bounded:
            raise StoreError("automatic maintenance must be bounded")
        with _gc_leader(self.root) as fd:
            return self._collect(max_entries, max_bytes, bounded, preview, fd if automatic else None)

    def _collect(self, max_entries, max_bytes, bounded, preview, leader):
        event = None
        if preview and not bounded:
            raise StoreError("preview requires bounded maintenance")
        if max_entries < 0 or max_bytes < 0:
            raise StoreError("cache limits must be nonnegative")
        lock = self.root / ".gc.lock"
        index = _index(self.root)
        _resume_gc(self.root, lock, preview)
        # A preview must acquire the final fence too. Defer immediately
        # on an active reader, before walking or hashing any package.
        with locked(lock, timeout=0, existing_only=preview):
            if any((self.root / "staging").iterdir()):
                raise StoreError("unclaimed staging data retained for recovery")
            if bounded and self.reference_index and not preview:
                for path in (index.parent, index):
                    mkdir(path)
            if leader is not None:
                event = _GcEvent(self, leader, max_entries, max_bytes, preview)
                completed = event.completed()
                if completed is not None:
                    return completed
        with locked(lock, exclusive=False, timeout=0, existing_only=preview):
            before = _gc_stamp(self.root)
            entries = []
            releases = []
            reference_bytes = 0
            reference_count = 0
            exclusive = {}
            sources = [self.root / "artifacts"]
            if bounded and self.reference_index and (not preview or index in before):
                sources.append(index)
            for source in sources:
                for path in sorted(source.iterdir()):
                    item = Entry(self, path.name)
                    item.path = path
                    manifest = item.read(verify=False) if bounded else item.read()
                    if manifest is None:
                        raise StoreBusy("shared package disappeared during verification")
                    size, pinned, free = _allocation(path, manifest, before)
                    if source == index:
                        if not _publisher(manifest):
                            raise StoreError("unrecognized package reference")
                        # Legacy publishers can refill artifacts without consulting this index.
                        if not pinned or (self.root / "artifacts" / path.name).exists():
                            releases.append(item)
                        reference_count += 1
                        reference_bytes += size
                    else:
                        # Never select mixed-link or legacy entries for the extra
                        # physical limit. Existing global limits remain independent.
                        if (leader is not None and self.reference_index and free and _publisher(manifest)
                                and all(before[path / _relative(r["path"])][5] == 1
                                        for r in manifest["receipt"]["artifacts"])):
                            exclusive[path.name] = free
                        entries.append((free == 0, before[path][7], path.name, item, size,
                                        pinned and _publisher(manifest)))
            initial_bytes = total = sum(row[4] for row in entries)
            entries.sort(key=lambda row: row[:3])
            # Select by publication time, with a deterministic key tie-breaker.
            # Do not charge a linked current or rollback to the warm cache.
            remaining = sum(exclusive.values())
            cold = set()
            for _, _, key, *_ in entries:
                if remaining <= EXCLUSIVE_BUDGET or len(exclusive) - len(cold) <= WARM_PUBLISHERS:
                    break
                if key in exclusive:
                    remaining -= exclusive[key]
                    cold.add(key)
            # Under the normal logical limits, move fully linked publishers
            # to the exact lookup index before sacrificing the last hot keys.
            exclusive_bytes = sum(exclusive.values())
            if exclusive and max_entries >= WARM_PUBLISHERS:
                newest = [row[2] for row in entries if row[2] in exclusive][-WARM_PUBLISHERS:]
                entries.sort(key=lambda row: (row[2] not in cold, row[2] in newest))
            evictions = []
            indexed = []
            pending = False
            if bounded:
                pending = len(releases) > GC_BATCH
                releases = releases[:GC_BATCH]
                for item in releases:
                    if item.read() is None:
                        raise StoreBusy("package reference disappeared")
            for _, _, key, item, size, pinned in entries:
                if key not in cold and len(entries) - len(evictions) <= max_entries and total <= max_bytes:
                    continue
                if bounded and len(releases) + len(evictions) >= GC_BATCH:
                    pending = True
                    break
                if bounded and item.read() is None:
                    raise StoreBusy("package disappeared before eviction")
                # Keep the original sealed directory only while every inode is
                # already shared. No new links, copies or access to group roots.
                if (bounded and self.reference_index and pinned and reference_count < MAX_REFERENCES
                        and reference_bytes + size <= MAX_REFERENCE_BYTES
                        and not (index / key).exists()):
                    retired = index / key
                    indexed.append(key)
                    reference_count += 1
                    reference_bytes += size
                else:
                    retired = self.root / "staging" / ("evicted-" + key + "-" + uuid.uuid4().hex)
                evictions.append((item.path, retired))
                total -= size
                exclusive_bytes -= exclusive.get(key, 0)

            detached = [(item.path, self.root / "staging" / ("evicted-" + item.key + "-" + uuid.uuid4().hex))
                        for item in releases]
            verified = {item.path: item for item in releases}
            verified.update({row[3].path: row[3] for row in entries})
            plans = {path: _detach_plan(verified[path], retired, before)
                     for path, retired in detached + evictions if retired.parent != index and not preview}

        # A publisher may have appeared while SHA-256 verification was in
        # progress. Defer the whole batch before the first rename on any change.
        with locked(lock, timeout=0, existing_only=preview):
            deadline = time.monotonic() + GC_RECHECK_SECONDS
            try:
                after = _gc_stamp(self.root, deadline=deadline)
            except (FileNotFoundError, NotADirectoryError) as error:
                raise StoreBusy("shared package inventory changed; retry maintenance") from error
            if before != after or time.monotonic() >= deadline:
                raise StoreBusy("shared package inventory changed or recheck expired")
            if preview:
                # The recheck and selection are real. No new links, renames
                # or payload unlinks, including superseded references.
                return {"schema": SCHEMA, "state": "no-op", "evicted": [], "indexed": [],
                        "released_references": [], "cache_logical_bytes": initial_bytes,
                        **({"gc_action": "scanned", "gc_recorded": event.finish()} if event else {}),
                        "staging_retained": sorted(p.name for p in (self.root / "staging").iterdir()),
                        **({"exclusive_payload_bytes": sum(exclusive.values())}
                           if leader is not None and self.reference_index else {}),
                        "preview": {"evictions": [p.name for p, _ in evictions],
                                    "index": indexed, "releases": [item.key for item in releases],
                                    "remaining_bytes": total, "more": pending,
                                    **({"remaining_exclusive_bytes": exclusive_bytes}
                                       if leader is not None and self.reference_index else {})}}
            # A ready candidate may be a hardlink to the cache payload.
            # Legacy publishers compare ctime during recovery, so keep EX
            # through the final unlink, not just the namespace detach.
            for path, retired in detached + evictions:
                if retired.parent != index:
                    _publish_detach(self.root, plans[path][1])
                os.rename(path, retired)
                fsync_dir(path.parent)
                fsync_dir(retired.parent)
                info = safe_path(retired, directory=True)
                if (info.st_dev, info.st_ino) != before[path][:2]:
                    raise StoreError("retired package identity changed; retained")
                if retired.parent == index:
                    continue
                intent = plans[path][0]
                # Only this live SH verification + EX inventory comparison may
                # skip a second digest. Never trust a journal for this shortcut.
                ct = {name: before[path / name][8] for name in intent["entries"]}
                _purge_gc(self.root, intent, verified_ctimes=ct)
            retained = sorted(path.name for path in (self.root / "staging").iterdir())
            recorded = bool(event and not pending and not retained and event.finish())
        return {"schema": SCHEMA, **({"gc_action": "scanned", "gc_recorded": recorded} if event else {}),
                "evicted": [path.name for path, _ in evictions],
                "cache_logical_bytes": total, "staging_retained": retained,
                **({"exclusive_payload_bytes": exclusive_bytes}
                   if leader is not None and self.reference_index else {}),
                "indexed": indexed, "released_references": [item.key for item in releases],
                **({"state": "deferred-busy", "reason": "verification batch exhausted"} if pending else {})}


class Entry:
    def __init__(self, store, key, identity=None):
        if HEX.fullmatch(key) is None:
            raise StoreError("invalid shared package key")
        self.store, self.key, self.identity = store, key, identity
        self.path = store.root / "artifacts" / key

    def lookup_exact(self):
        """Use only under claim(). The old GC fence also protects index reads."""
        manifest = self.read()
        if manifest is not None:
            if not _publisher(manifest):
                raise StoreError("missing exact publisher evidence")
            return manifest
        if not self.store.reference_index:
            return None
        reference = Entry(self.store, self.key, self.identity)
        reference.path = _index(self.store.root) / self.key
        manifest = reference.read()
        if manifest is None:
            return None
        if not _publisher(manifest):
            raise StoreError("missing exact publisher evidence")
        self.path = reference.path
        return manifest

    def read(self, *, verify=True):
        if not self.path.exists() and not self.path.is_symlink():
            return None
        safe_path(self.path, directory=True)
        manifest_path = self.path / "manifest.json"
        metadata = safe_path(manifest_path)
        if metadata.st_size > 8 * 1024**2 or metadata.st_nlink != 1:
            raise StoreError("invalid shared package manifest")
        raw = manifest_path.read_bytes()
        value = json.loads(raw)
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
            if verify:
                _verify(self.path / relative, record, sealed=True)
            else:
                info = safe_path(self.path / relative)
                if (record.get("mode") not in {"100644", "100755"}
                        or record.get("size") != info.st_size or stat.S_IMODE(info.st_mode) != _sealed_mode(record)
                        or not HEX.fullmatch(str(record.get("sha256")))):
                    raise StoreError("unexpected shared payload metadata")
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
        if verify:
            self.verified_manifest = value
            self.manifest_digest = hashlib.sha256(raw).hexdigest()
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

    def require_publication_slot(self, *, replay=None):
        """Under the key lock, reject a competing build before invoking Make."""
        directory = self.store.root / "staging"
        safe_path(directory, directory=True)
        for item in directory.iterdir():
            if item.name.startswith(("publishing-v1-" + self.key + "-", self.key + "-")) and item != replay:
                raise StoreError("pending publication requires its original ready producer")

    def publish(self, candidate, receipt):
        if self.read() is not None:
            raise StoreError("shared package already published")
        # The key lock serializes publishers. A ready producer may die during
        # any link. Bind its exact private generation before the first link so
        # recovery can finish that publication without adopting unknown data.
        if (receipt.get("state") != "succeeded" or not isinstance(receipt.get("artifacts"), list)
                or not receipt["artifacts"]):
            raise StoreError("invalid publisher receipt")
        owner = _payload_identity(safe_path(candidate, directory=True))[:5]
        sealed = {}
        for record in receipt["artifacts"]:
            relative = _relative(record["path"])
            if relative in sealed or relative.parts[0] == "manifest.json":
                raise StoreError("duplicate or reserved artifact")
            sealed[relative] = _payload_identity(_seal_artifact(candidate / relative, record))
        directories = {p for name in sealed for p in name.parents if p != PurePosixPath(".")}
        if directories.intersection(sealed):
            raise StoreError("publisher path collision")
        binding = dict(candidate=[str(candidate), *owner], inputs=self.identity, receipt=receipt,
                       artifacts={str(name): values for name, values in sealed.items()})
        digest = hashlib.sha256(canonical(binding)).hexdigest()
        document = dict(schema=SCHEMA, key=self.key, inputs=self.identity, receipt=receipt,
                        publication_sha256="0" * 64)
        if len(canonical(document)) > 8 * 1024**2:
            raise StoreError("publisher manifest too large")
        stage = self.store.root / "staging" / ("publishing-v1-" + self.key + "-" + digest)
        self.require_publication_slot(replay=stage)
        try:
            stage.mkdir(mode=0o700)
            fresh = True
        except FileExistsError:
            fresh = False
        identity = _payload_identity(safe_path(stage, directory=True))[:5]
        if identity[2] != stat.S_IFDIR | 0o700 or identity[3] != os.geteuid():
            raise StoreError("invalid publisher staging ownership")
        document["publication_sha256"] = hashlib.sha256(canonical([digest, identity])).hexdigest()
        raw = canonical(document)
        manifest = stage / "manifest.json"
        if not any(stage.iterdir()):
            # An anonymous inode cannot leave a partial manifest after ENOSPC
            # or SIGKILL. An empty stage is already bound to this generation
            # by its full digest and can safely retry the same operation.
            directory = os.open(stage, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            try:
                if _payload_identity(os.fstat(directory))[:5] != identity:
                    raise StoreError("publisher stage changed before manifest")
                publish_record(directory, "manifest.json", raw)
            finally:
                os.close(directory)

        def inspect_stage(*, complete):
            if (_payload_identity(safe_path(stage, directory=True))[:5] != identity
                    or _payload_identity(safe_path(candidate, directory=True))[:5] != owner):
                raise StoreError("publisher directory changed")
            if not manifest.exists():
                raise StoreError("unclaimed publication without manifest")
            info = safe_path(manifest)
            if (info.st_nlink != 1 or info.st_uid != os.geteuid() or info.st_size != len(raw)
                    or manifest.read_bytes() != raw):
                raise StoreError("publisher staging proof differs")
            pending = [stage]
            present = set()
            while pending:
                for path in pending.pop().iterdir():
                    relative = path.relative_to(stage)
                    if path == manifest:
                        continue
                    if relative in directories:
                        safe_path(path, directory=True)
                        pending.append(path)
                    elif relative in sealed and _payload_identity(safe_path(path)) == sealed[relative]:
                        present.add(relative)
                    else:
                        raise StoreError("unrecorded publication staging content")
            if complete and present != set(sealed):
                raise StoreError("publisher payload is incomplete")
            return present

        present = inspect_stage(complete=False)
        fsync_dir(stage.parent)
        for directory in sorted(directories, key=lambda x: len(x.parts)):
            mkdir(stage / directory)
        for relative, expected in sealed.items():
            source = candidate / relative
            target = stage / relative
            if relative not in present:
                os.link(source, target, follow_symlinks=False)
            descriptor = os.open(target, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
            try:
                if (_payload_identity(os.fstat(descriptor)) != expected
                        or _payload_identity(safe_path(source)) != expected):
                    raise StoreError("sealed artifact changed while linking")
                os.fsync(descriptor)
            finally:
                os.close(descriptor)
        children = sorted(directories, key=lambda x: -len(x.parts))
        for directory in children:
            fsync_dir(stage / directory)
        fsync_dir(stage)
        inspect_stage(complete=True)
        if self.path.exists() or self.path.is_symlink():
            raise StoreError("publisher destination appeared")
        try:
            os.rename(stage, self.path)
        except OSError:
            # Only roll back our own just-created, fully verified links. A
            # resumed or ambiguous transaction remains intact for recovery.
            if fresh and stage.exists():
                inspect_stage(complete=True)
                for relative, expected in sealed.items():
                    target = stage / relative
                    if (_payload_identity(safe_path(target)) != expected
                            or _payload_identity(safe_path(candidate / relative)) != expected):
                        raise StoreError("publication changed before rollback")
                    target.unlink()
                for directory in children:
                    (stage / directory).rmdir()
                inspect_stage(complete=False)
                manifest.unlink()
                stage.rmdir()
                fsync_dir(stage.parent)
            raise
        fsync_dir(self.path.parent)
        fsync_dir(stage.parent)
