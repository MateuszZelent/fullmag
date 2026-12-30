"""Retire exact inactive package namespaces under the host's group lease."""
from contextlib import ExitStack, contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import stat
import uuid

from backend_shared_store import StoreBusy, StoreError, HEX, canonical, locked, safe_path

SCHEMA = 'fullmag.shared-group-retirement.v2'
MARKER = Path('.development/cache-maintenance/.fullmag-backend-cache-owner.json')
_MAX_INTENT = 8 * 1024 * 1024
_MAX_ENTRIES = 16000
_DIRECTORY = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
_FILE = os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK


class GroupPreflightBusy(StoreBusy):
    """The shared GC lock was unavailable before touching any group."""


class GroupPreflightRejected(StoreError):
    """The inventory failed before this invocation published or removed anything."""


def _mount(fd):
    # st_dev alone does not distinguish a bind mount of the same filesystem.
    with open('/proc/self/fdinfo/' + str(fd), encoding='ascii') as info:
        for line in info:
            if line.startswith('mnt_id:'):
                return int(line.split()[1])
    raise StoreError('mount identity unavailable')


@contextmanager
def _directory(path):
    if not path.is_absolute() or '..' in path.parts:
        raise StoreError('unsafe retirement path')
    fd = os.open('/', _DIRECTORY)
    try:
        for name in path.parts[1:]:
            child = os.open(name, _DIRECTORY, dir_fd=fd)
            os.close(fd)
            fd = child
        yield fd
    finally:
        os.close(fd)


def _identity(info):
    return [info.st_dev, info.st_ino, info.st_mode, info.st_uid, info.st_gid]


@contextmanager
def _entry(parent, name, mount, *, directory):
    before = os.stat(name, dir_fd=parent, follow_symlinks=False)
    if not (stat.S_ISDIR if directory else stat.S_ISREG)(before.st_mode):
        raise StoreError('unsafe group entry type')
    fd = os.open(name, _DIRECTORY if directory else _FILE, dir_fd=parent)
    try:
        metadata = os.fstat(fd)
        if (_identity(metadata) != _identity(before) or _mount(fd) != mount
                or metadata.st_uid != os.geteuid()):
            raise StoreError('group entry changed, has foreign ownership or crosses a mount')
        yield fd
    finally:
        os.close(fd)


def _read(fd, maximum):
    info = os.fstat(fd)
    if info.st_nlink != 1 or info.st_size > maximum:
        raise StoreError('retirement record is not a bounded single-link file')
    with os.fdopen(fd, 'rb', closefd=False) as stream:
        raw = stream.read(maximum + 1)
    if len(raw) != info.st_size:
        raise StoreError('retirement record changed during read')
    try:
        return json.loads(raw)
    except ValueError as error:
        raise StoreError('malformed retirement record') from error


def _stamp(info):
    # A legitimate claim in a different group may add or remove a link to a
    # sealed file. Its ctime and link count are not stable content evidence.
    return (_identity(info), info.st_size, info.st_mtime_ns,
            info.st_ctime_ns if info.st_mode & 0o222 and info.st_nlink == 1 else None)


def _file_digest(fd):
    digest = hashlib.sha256()
    while chunk := os.read(fd, 1024 * 1024):
        digest.update(chunk)
    return digest.hexdigest()


def _inventory(group, mount):
    items = {}
    marker = None

    def scan(directory, prefix):
        nonlocal marker
        if prefix.count('/') > 64:
            raise StoreError('group intent depth limit exceeded')
        for name in sorted(os.listdir(directory)):
            relative = prefix + name
            if (relative == '.development/rotation.pending.json'
                    or relative.startswith('.development/candidates/')):
                raise StoreError('pending rotation or candidate prevents retirement')
            if len(items) >= _MAX_ENTRIES:
                raise StoreError('group intent entry limit exceeded')
            directory_entry = stat.S_ISDIR(os.stat(name, dir_fd=directory, follow_symlinks=False).st_mode)
            with _entry(directory, name, mount, directory=directory_entry) as fd:
                info = os.fstat(fd)
                record = {'identity': _identity(info), 'type': 'directory' if directory_entry else 'file'}
                items[relative] = record
                if directory_entry:
                    scan(fd, relative + '/')
                    continue
                digest = _file_digest(fd)
                if relative == MARKER.as_posix():
                    os.lseek(fd, 0, os.SEEK_SET)
                    marker = _read(fd, 16384)
                if _stamp(os.fstat(fd)) != _stamp(info):
                    raise StoreError('group file changed during inventory')
                record.update(size=info.st_size, mtime_ns=info.st_mtime_ns,
                              ctime_ns=_stamp(info)[-1], sha256=digest)
    scan(group, '')
    return items, marker


def _publish(archive, key, intent):
    data = canonical(intent)
    if len(data) > _MAX_INTENT:
        raise StoreError('retirement manifest too large')
    temporary = key + '.' + uuid.uuid4().hex + '.tmp'
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
    with os.fdopen(os.open(temporary, flags, 0o600, dir_fd=archive), 'wb') as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())
    # Both the group directory flock and the BuildControl operation lease
    # remain held across publication, unlink and the final parent sync.
    os.replace(temporary, key + '.json', src_dir_fd=archive, dst_dir_fd=archive)
    os.fsync(archive)


def _previous(archive, key, volume, plan_sha256):
    try:
        os.stat(key + '.json', dir_fd=archive, follow_symlinks=False)
    except FileNotFoundError:
        return None
    with _entry(archive, key + '.json', _mount(archive), directory=False) as fd:
        intent = _read(fd, _MAX_INTENT)
    if (not isinstance(intent, dict) or intent.get('schema') != SCHEMA
            or intent.get('unit_key') != key or intent.get('volume_name') != volume
            or 'plan_sha256' not in intent or intent['plan_sha256'] != plan_sha256
            or not isinstance(intent.get('entries'), dict)
            or intent.get('sha256') != hashlib.sha256(canonical(
                {k: v for k, v in intent.items() if k != 'sha256'})).hexdigest()):
        raise StoreError('retirement requires an exact v2 intent for this plan; legacy evidence retained')
    return intent


def _manifest(group, key, volume, mount, plan_sha256, previous):
    entries, marker = _inventory(group, mount)
    identity = _identity(os.fstat(group))
    expected = dict(schema='fullmag.backend-build-cache-owner.v2', state='owned',
                    unit_key=key, owner_id=key, role='package', volume_name=volume, uid=65532, gid=65532)
    if previous is not None:
        if (previous.get('directory_identity') != identity
                or any(previous['entries'].get(k) != item for k, item in entries.items())):
            raise StoreError('group differs from its durable retirement manifest')
        if marker is None:
            # The only legal tail after marker removal is its empty ancestry.
            if not set(entries).issubset({str(p) for p in MARKER.parents}):
                raise StoreError('owner marker disappeared before group cleanup')
        elif previous.get('marker') != marker or marker != expected:
            raise StoreError('group owner marker changed')
        return previous, entries
    if entries and marker != expected:
        raise StoreError('group owner marker differs')
    files = [entry for entry in entries.values() if entry['type'] == 'file']
    intent = dict(schema=SCHEMA, unit_key=key, volume_name=volume,
                  directory_identity=identity, marker=marker, plan_sha256=plan_sha256,
                  file_count=len(files), logical_bytes=sum(item['size'] for item in files), entries=entries)
    intent['sha256'] = hashlib.sha256(canonical(intent)).hexdigest()
    return intent, entries


def _remove(directory, prefix, entries, mount, *, verified_ctimes=None):
    # Process the marker's ancestry last at every level.
    names = sorted(os.listdir(directory), key=lambda n: (
        prefix + n in {str(p) for p in MARKER.parents} or prefix + n == str(MARKER), n))
    for name in names:
        relative = prefix + name
        record = entries.get(relative)
        if record is None:
            raise StoreError('new entry appeared during retirement')
        is_dir = record['type'] == 'directory'
        with _entry(directory, name, mount, directory=is_dir) as fd:
            if is_dir:
                _remove(fd, relative + '/', entries, mount, verified_ctimes=verified_ctimes)
            info = os.stat(name, dir_fd=directory, follow_symlinks=False)
            if _identity(info) != record['identity'] or not os.path.samestat(info, os.fstat(fd)):
                raise StoreError('group entry changed before removal')
            if not is_dir:
                if _stamp(info)[1:] != (record['size'], record['mtime_ns'], record['ctime_ns']):
                    raise StoreError('file changed before unlink')
                if relative == str(MARKER):
                    os.fsync(directory)
                # An open writer can change a sealed inode and restore mtime.
                # Keep the host lease and consumer fence, then compare bytes
                # on the opened inode and recheck the directory entry.
                # GC has a fresh digest bound to the exact ctime across
                # the lock transition. Group retirement and crash replay
                # always rehash. A changed link count also forces a rehash.
                fresh = verified_ctimes is not None and verified_ctimes.get(relative) == info.st_ctime_ns
                if not fresh and _file_digest(fd) != record['sha256']:
                    raise StoreError('file changed before unlink')
                opened = os.fstat(fd)
                named = os.stat(name, dir_fd=directory, follow_symlinks=False)
                if (any(_stamp(value) != _stamp(info) for value in (opened, named))
                        or (verified_ctimes is not None and any(
                            value.st_ctime_ns != info.st_ctime_ns for value in (opened, named)))):
                    raise StoreError('file changed before unlink')
                os.unlink(name, dir_fd=directory)
            else:
                os.rmdir(name, dir_fd=directory)
    os.fsync(directory)


def retire(root, unit_keys, volume_name, archive, *, plan_sha256=None):
    """The host proves the selected units have no remaining consumers."""
    root, archive = Path(root), Path(archive)
    if (not isinstance(unit_keys, list) or len(unit_keys) > 128
            or any(not isinstance(key, str) or not HEX.fullmatch(key) for key in unit_keys)
            or unit_keys != sorted(set(unit_keys))
            or plan_sha256 is not None and not HEX.fullmatch(plan_sha256)):
        raise StoreError('retirement unit keys or plan digest are invalid')
    safe_path(root, directory=True)
    safe_path(archive, directory=True)
    records = []
    with ExitStack() as stack:
        store = stack.enter_context(_directory(root))
        folder = stack.enter_context(_directory(archive))
        os.fsync(folder)
        with _directory(archive.parent) as parent:
            os.fsync(parent)
        # Keep the existing shared lock inode. Removing this group's links
        # must not lock out another group's unrelated package claim.
        try:
            stack.enter_context(locked(root / '.gc.lock', exclusive=False, timeout=0))
        except StoreBusy as error:
            raise GroupPreflightBusy("shared cache is busy before retirement") from error
        mount = _mount(store)
        groups = stack.enter_context(_entry(store, 'groups', mount, directory=True))
        pending = []
        # Validate all units before the first durable intent or payload unlink.
        for key in unit_keys:
            prior = _previous(folder, key, volume_name, plan_sha256)
            try:
                os.stat(key, dir_fd=groups, follow_symlinks=False)
            except FileNotFoundError:
                records.append({'unit_key': key, 'state': 'absent'})
                continue
            group = stack.enter_context(_entry(groups, key, mount, directory=True))
            try:
                fcntl.flock(group, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as error:
                raise StoreError('group retirement is already active') from error
            try:
                intent, entries = _manifest(group, key, volume_name, mount, plan_sha256, prior)
            except StoreError as error:
                # This catch must stay strictly before the publication loop.
                raise GroupPreflightRejected(str(error)) from error
            pending.append((key, group, intent, entries, prior is None))
        for key, group, intent, entries, fresh in pending:
            if fresh:
                _publish(folder, key, intent)
            if not os.path.samestat(os.stat(key, dir_fd=groups, follow_symlinks=False), os.fstat(group)):
                raise StoreError('group directory changed before removal')
            _remove(group, '', entries, mount)
            if not os.path.samestat(os.stat(key, dir_fd=groups, follow_symlinks=False), os.fstat(group)):
                raise StoreError('group directory changed during removal')
            os.rmdir(key, dir_fd=groups)
            os.fsync(groups)
            records.append({'unit_key': key, 'state': 'removed', 'file_count': intent['file_count'],
                            'manifest_sha256': intent['sha256']})
        for key in unit_keys:
            try:
                os.stat(key, dir_fd=groups, follow_symlinks=False)
            except FileNotFoundError:
                continue
            raise StoreError('group directory appeared after removal')
        os.fsync(groups)
    return {'schema': SCHEMA, 'state': 'succeeded', 'unit_keys': unit_keys,
            'groups': sorted(records, key=lambda record: record['unit_key'])}
