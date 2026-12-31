"""Filesystem admission accounting for the managed Linux DEV storage helper.

The launcher authenticates the engine, mount, writer leases, trusted policy and
attribution/terminal evidence. Its observe callback must perform a fresh bounded
measurement, with no work locks, GC, scans of payloads or network operations.
No lock leaves a call to this module. Lost clients never release obligations.
No host paths, environment-based budget overrides or implicit quota claims.
"""
from __future__ import annotations

from collections.abc import Callable, Mapping
from contextlib import contextmanager
from dataclasses import asdict, dataclass, field
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import stat
import time


SHARED_ROOT = Path("/opt/fullmag/shared-backend")
SCHEMA = "fullmag.disk-budget.v1"
POLICY_SCHEMA = "fullmag.disk-budget-policy.v1"
MIN_FREE_BUILD_BYTES = 32 * 1024**3
JOURNAL_BYTES = 256 * 1024
JOURNAL_INODES = 4
MAX_ACTIVE = 48
MAX_HISTORY = 32
SMALL = frozenset({"stop", "drain", "recovery"})
KINDS = SMALL | {"build", "restore", "warm", "maintenance", "test", "frontend", "pull"}
HEX = re.compile("[0-9a-f]{64}")
LABEL = re.compile("[A-Za-z0-9][A-Za-z0-9_.:@-]{0,191}")
DIMENSIONS = ("total_bytes", "package_bytes", "evictable_cache_bytes", "private_test_bytes", "io_bytes")


class BudgetError(RuntimeError):
    """Missing or conflicting accounting evidence. Never retry by resetting state."""


def _check(condition, detail):
    if not condition:
        raise BudgetError(detail)


def _unsigned(*numbers):
    _check(all(type(n) is int and 0 <= n < 2**63 for n in numbers), "invalid byte count or revision")


def _labels(*values):
    _check(all(isinstance(value, str) and LABEL.fullmatch(value) for value in values),
           "invalid budget identity")


def _bytes(document):
    return json.dumps(document, sort_keys=True, separators=(",", ":"), allow_nan=False).encode("ascii")


def _digest(document):
    return hashlib.sha256(_bytes(document)).hexdigest()


@dataclass(frozen=True)
class PeakBytes:
    """Unique growth in one domain. Subsets can overlap, e.g. cache and packages."""
    total_bytes: int
    package_bytes: int = 0
    evictable_cache_bytes: int = 0
    private_test_bytes: int = 0
    io_bytes: int = 0

    def __post_init__(self):
        _unsigned(*asdict(self).values())
        _check(self.total_bytes >= max(self.package_bytes, self.evictable_cache_bytes, self.private_test_bytes),
               "category exceeds unique total")


def estimate_peak(phase, profile, history, *, margin_percent=10) -> PeakBytes:
    """Per-dimension ceiling of the cold profile and measured p95 plus margin."""
    _unsigned(margin_percent)
    cold = profile.get(phase)
    samples = history.get(phase, ())
    _check(isinstance(cold, PeakBytes) and all(isinstance(item, PeakBytes) for item in samples),
           "missing measured cold profile or invalid phase history")

    def estimate(name):
        values = sorted(getattr(item, name) for item in samples)
        p95 = values[(95 * len(values) + 99) // 100 - 1] if values else 0
        return max(getattr(cold, name), (p95 * (100 + margin_percent) + 99) // 100)

    return PeakBytes(*(estimate(name) for name in DIMENSIONS))


def combine_peaks(peaks, *, serial_proof=None) -> PeakBytes:
    """Only the launcher may supply a verified non-overlap proof digest."""
    peaks = tuple(peaks)
    _check(all(isinstance(item, PeakBytes) for item in peaks), "invalid peak dimensions")
    if serial_proof is not None:
        _check(isinstance(serial_proof, str) and HEX.fullmatch(serial_proof) and peaks, "invalid serial proof")
    aggregate = max if serial_proof is not None else sum
    return PeakBytes(*(aggregate(getattr(item, name) for item in peaks) for name in DIMENSIONS))


@dataclass(frozen=True)
class Location:
    role: str
    filesystem_id: str
    free_bytes: int
    free_inodes: int


def measure_location(role, descriptor) -> Location:
    """Observe an attested, already open directory in a single guest namespace.

    Device IDs group mount aliases inside a probe. The caller must bind these
    groups to stable store/physical-domain IDs before creating a Domain.
    """
    info = os.fstat(descriptor)
    _check(stat.S_ISDIR(info.st_mode), "capacity probe requires a directory descriptor")
    measurement = os.fstatvfs(descriptor)
    _check(measurement.f_frsize > 0, "missing filesystem block size")
    _unsigned(measurement.f_bavail, measurement.f_favail)
    return Location(role, f"device-{info.st_dev}", measurement.f_bavail * measurement.f_frsize,
                    measurement.f_favail)


def group_locations(locations):
    """Group attested capacity domains, never sum aliases or project root space."""
    groups = {}
    seen = set()
    for item in locations:
        _labels(item.role, item.filesystem_id)
        _unsigned(item.free_bytes, item.free_inodes)
        _check(item.role not in seen, "duplicate capacity probe")
        seen.add(item.role)
        group = groups.setdefault(item.filesystem_id, dict(
            roles=[], free_bytes=item.free_bytes, free_inodes=item.free_inodes))
        group["roles"].append(item.role)
        for key in ("free_bytes", "free_inodes"):
            group[key] = min(group[key], getattr(item, key))
    _check(seen == {"images", "builder", "packages", "private"}, "incomplete filesystem coverage")
    return groups


@dataclass(frozen=True)
class Policy:
    capacity_limit_bytes: int
    package_limit_bytes: int
    evictable_cache_limit_bytes: int
    private_test_limit_bytes: int
    min_free_bytes: int
    recovery_reserve_bytes: int
    maintenance_parallelism: int
    maintenance_io_bytes: int

    def __post_init__(self):
        _unsigned(*asdict(self).values())
        _check(self.min_free_bytes >= MIN_FREE_BUILD_BYTES
               and JOURNAL_BYTES <= self.recovery_reserve_bytes <= self.min_free_bytes
               and self.capacity_limit_bytes > 0 and self.maintenance_parallelism > 0
               and self.maintenance_io_bytes > 0, "unsafe budget policy")

    @property
    def sha256(self):
        return _digest({"schema": POLICY_SCHEMA, **asdict(self)})


def pressure(policy, used_bytes):
    _unsigned(used_bytes)
    limit = policy.capacity_limit_bytes
    return {
        "target_recovery_bytes": used_bytes - limit * 70 // 100 if used_bytes * 100 >= 80 * limit else 0,
        "suppress_optional_warming": used_bytes * 100 >= 90 * limit,
    }


def package_floor(policy, unique_pinned, candidates, candidate_bytes, transaction_bytes):
    """The protected map has already been deduplicated by the trusted inventory."""
    _unsigned(*unique_pinned.values(), candidates, candidate_bytes, transaction_bytes)
    floor = sum(unique_pinned.values()) + candidates * candidate_bytes + transaction_bytes
    largest = sorted(unique_pinned.items(), key=lambda item: (-item[1], item[0]))[:10]
    return {"minimum_bytes": floor, "deficit_bytes": max(0, floor - policy.package_limit_bytes),
            "largest_protected": [{"id": name, "bytes": size} for name, size in largest]}


@dataclass(frozen=True)
class Attempt:
    attempt_id: str
    group: str
    holder: str
    phase: str
    kind: str = "build"
    shared_key: str = ""

    def __post_init__(self):
        _labels(self.attempt_id, self.group, self.holder, self.phase)
        _check(self.kind in KINDS and (self.shared_key == "" or
               (isinstance(self.shared_key, str) and HEX.fullmatch(self.shared_key))), "unknown budget operation")


@dataclass(frozen=True)
class TerminalProof:
    token: str
    revision: int
    state: str
    receipt_sha256: str
    engine_terminal: bool
    builder_terminal: bool
    leases_rechecked: bool


@dataclass(frozen=True)
class Capacity:
    free_bytes: int
    free_inodes: int
    used: PeakBytes
    coverage: str = "unknown"
    managed_mount: bool = False
    helper_ready: bool = False
    legacy_writers: bool = False
    parent_required: bool = False
    parent_free_bytes: int | None = None
    # The helper attributes a disjoint, already visible cumulative growth to
    # each token. A global drop in free space is never such attribution.
    attributed: Mapping[str, PeakBytes] = field(default_factory=dict)
    terminals: Mapping[str, TerminalProof] = field(default_factory=dict)
    active_holders: Mapping[str, str] = field(default_factory=dict)

    def __post_init__(self):
        _unsigned(self.free_bytes, self.free_inodes)
        if self.parent_free_bytes is not None:
            _unsigned(self.parent_free_bytes)
        _check(all(type(flag) is bool for flag in (
            self.managed_mount, self.helper_ready, self.legacy_writers, self.parent_required)),
            "ambiguous capacity evidence")
        allocated = combine_peaks(self.attributed.values())
        _check(all(getattr(allocated, name) <= getattr(self.used, name) for name in DIMENSIONS[:-1]),
               "confirmed growth exceeds measured unique bytes")

    @property
    def available(self):
        return self.free_bytes if self.parent_free_bytes is None else min(self.free_bytes, self.parent_free_bytes)


@dataclass(frozen=True)
class Domain:
    engine_id: str
    store_id: str
    filesystem_id: str
    policy: Policy
    observe: Callable[[], Capacity] = field(repr=False, compare=False)

    journal_root: Path | None = field(default=None, repr=False)
    journal_identity: tuple[int, int] | None = field(default=None, repr=False)
    uuid_bound: bool = False

    def __post_init__(self):
        _labels(self.engine_id, self.store_id, self.filesystem_id)
        _check(isinstance(self.policy, Policy) and callable(self.observe), "invalid domain")

    def binding(self):
        return {"engine_id": self.engine_id, "store_id": self.store_id, "filesystem_id": self.filesystem_id,
                "policy_schema": POLICY_SCHEMA, "policy_sha256": self.policy.sha256,
                "protection": "admission-control"}


@dataclass(frozen=True)
class Grant:
    domain: Domain
    attempt: Attempt
    generation: str
    peak: PeakBytes
    remaining: PeakBytes
    token: str
    revision: int
    status: str = field(default="granted", init=False)

    def to_record(self):
        return {**self.domain.binding(), "attempt": asdict(self.attempt), "generation": self.generation,
                "peak": asdict(self.peak), "remaining": asdict(self.remaining),
                "token": self.token, "revision": self.revision}


@dataclass(frozen=True)
class Wait:
    reason: str
    deficit_bytes: int = 0
    queued_since_ns: int | None = None
    status: str = field(default="wait", init=False)


def _blocked(capacity, kind):
    if capacity.managed_mount is not True or capacity.helper_ready is not True:
        return Wait("missing-managed-helper")
    if capacity.free_inodes < JOURNAL_INODES or capacity.available < JOURNAL_BYTES:
        return Wait("journal-unavailable", max(0, JOURNAL_BYTES - capacity.available))
    if kind not in SMALL:
        if capacity.legacy_writers or capacity.coverage not in {"single-domain", "enforced-partition"}:
            return Wait("uncovered-writers")
        if capacity.parent_required and capacity.parent_free_bytes is None:
            return Wait("missing-parent-measurement")
    return None


def diagnose(capacity, policy):
    """Read-only preflight never bootstraps a ledger, downloads tools or runs GC."""
    blocked = _blocked(capacity, "build")
    return {"read_only": True, **pressure(policy, capacity.used.total_bytes),
            "available_bytes": capacity.available, "free_inodes": capacity.free_inodes,
            "can_journal": _blocked(capacity, "recovery") is None,
            "blocker": blocked.reason if blocked else None, "policy_sha256": policy.sha256}


def _request_id(attempt, generation):
    _labels(generation)
    return _digest([attempt.group, attempt.attempt_id, generation])


def _unique(items):
    values = dict(items)
    _check(len(items) == len(values), "duplicate budget record field")
    return values


def _read(path):
    fd = os.open(path, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(fd)
        _check(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and 0 < info.st_size <= JOURNAL_BYTES,
               "unsafe disk budget journal")
        raw = stream.read(JOURNAL_BYTES + 1)
        _check(len(raw) == info.st_size and os.path.samestat(info, path.lstat()), "changed budget record")
    state = json.loads(raw, object_pairs_hook=_unique)
    _check(isinstance(state, dict) and state.pop("sha256", None) == _digest(state), "budget checksum differs")
    return state


def _journal_room(base=None):
    # The package volume containing the journal can differ from the actual
    # workload location (e.g. BuildKit). Keep the last durable state on ENOSPC.
    base = base or SHARED_ROOT
    _check(base.resolve(strict=True) == base, "unsafe shared package root")
    usage = os.statvfs(base)
    return (usage.f_favail >= JOURNAL_INODES and usage.f_frsize > 0
            and usage.f_bavail * usage.f_frsize >= JOURNAL_BYTES)


def _write(path, state):
    _check(_journal_room(path.parent.parent), "journal storage has no emergency headroom")
    state["revision"] += 1
    data = _bytes({**state, "sha256": _digest(state)})
    _check(len(data) <= JOURNAL_BYTES, "disk budget journal capacity reached")
    pending = path.with_suffix(".pending")
    # O_EXCL keeps unconfirmed remnants protected for explicit recovery.
    fd = os.open(pending, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC | os.O_NOFOLLOW, 0o600)
    info = os.fstat(fd)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
        _check(os.path.samestat(info, pending.lstat()) and pending.lstat().st_nlink == 1, "changed staged journal")
        os.replace(pending, path)
        _sync(path.parent)
    finally:
        if pending.exists() and os.path.samestat(info, pending.lstat()) and pending.lstat().st_nlink == 1:
            pending.unlink()


def _sync(directory):
    fd = os.open(directory, os.O_DIRECTORY | os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def _bind_lock_devices(domain, state, root, info):
    """WSL can renumber a mounted disk across boots. Never replace a lock or a ticket."""
    pin = state["lock"]
    _check(isinstance(pin, list) and len(pin) == 2 and all(type(n) is int and n > 0 for n in pin)
           and pin[1] == info.st_ino and info.st_dev == root.stat().st_dev, "budget lock changed")
    if pin[0] == info.st_dev:
        return
    # The caller already checked the checksum, machine, graph, filesystem UUID,
    # user, journal directory and policy. Non-UUID domains require exact st_dev.
    _check(domain.uuid_bound and domain.journal_identity is not None
           and domain.journal_identity[0] == info.st_dev and info.st_size == 1
           and info.st_uid == os.getuid(), "budget lock device changed")
    for ticket in state["waiting"].values():
        owner = ticket.get("owner")
        if owner is None:
            continue
        _check(isinstance(owner, list) and len(owner) == 3 and all(type(n) is int for n in owner)
               and 0 <= owner[0] < MAX_ACTIVE and owner[1] == pin[0], "invalid queue owner")
        slot = (root / f"waiter-{owner[0]}.lock").lstat()
        _check(stat.S_ISREG(slot.st_mode) and slot.st_nlink == 1 and slot.st_uid == info.st_uid
               and (slot.st_dev, slot.st_ino) == (info.st_dev, owner[2]), "queue ownership changed")
        owner[1] = info.st_dev
    # Normalize before computing the baseline. Read-only calls remain read-only,
    # and the next real transaction persists all device numbers atomically.
    pin[0] = info.st_dev


@contextmanager
def _transaction(domain, *, bootstrap=False):
    """No upgrades, no GC and no acquisitions of work locks under this lock."""
    import fcntl

    try:
        base = domain.journal_root or SHARED_ROOT
        root = base / "maintenance-v1"

        def verify_root():
            info = base.stat()
            _check(base.resolve(strict=True) == base and (domain.journal_identity is None or
                   domain.journal_identity == (info.st_dev, info.st_ino)), "unsafe shared package root")

        verify_root()
        if bootstrap and not root.exists():
            root.mkdir(mode=0o750, exist_ok=True)
            _sync(base)
        _check(root.resolve(strict=True) == root and root.stat().st_dev == base.stat().st_dev,
               "budget directory must reside in the shared packages volume")
        path = root / ("disk-budget-" + _digest(domain.filesystem_id) + ".json")
        lock = path.with_suffix(".lock")
        flags = os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK
        fd = os.open(lock, flags | (os.O_CREAT if bootstrap else 0), 0o600)
        try:
            deadline = time.monotonic() + 2.0
            while True:
                try:
                    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except BlockingIOError:
                    _check(time.monotonic() < deadline, "disk budget recheck is busy")
                    time.sleep(0.005)
            info = os.fstat(fd)
            _check(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and os.path.samestat(info, lock.lstat()),
                   "unsafe budget lock")
            pending = path.with_suffix(".pending")
            _check(not (pending.exists() or pending.is_symlink()), "unconfirmed budget write retained")
            if path.exists() or path.is_symlink():
                state = _read(path)
                _check(set(state) == {"schema", "domain", "lock", "revision", "active", "waiting", "closed"}
                       and state["schema"] == SCHEMA and state["domain"] == domain.binding(),
                       "budget lock, domain or approved policy changed")
                _bind_lock_devices(domain, state, root, info)
            else:
                _check(bootstrap and info.st_size == 0, "previously initialized budget is missing")
                state = {"schema": SCHEMA, "domain": domain.binding(), "revision": 0,
                         "lock": [info.st_dev, info.st_ino],
                         "active": {}, "waiting": {}, "closed": []}
            original = _digest(state)
            yield state
            verify_root()
            if original != _digest(state):
                _check(os.path.samestat(info, lock.lstat()) and lock.lstat().st_nlink == 1,
                       "budget lock changed during decision")
                _write(path, state)
                if info.st_size == 0:
                    _check(os.write(fd, b"1") == 1, "budget initialization failed")
                    os.fsync(fd)
                    _sync(root)
        finally:
            os.close(fd)
    except (OSError, ValueError, TypeError, KeyError) as error:
        raise BudgetError("disk accounting unavailable; retain the last durable obligations") from error


def _remaining(peak, credit):
    values = [max(0, getattr(peak, name) - getattr(credit, name)) for name in DIMENSIONS[:-1]]
    values[0] = max(values)
    return PeakBytes(*values, io_bytes=peak.io_bytes)


def _maximum(first, second):
    return PeakBytes(*(max(getattr(first, name), getattr(second, name)) for name in DIMENSIONS))


def _outstanding(current, row):
    # A previous credit is bounded by the bytes still attributable now.
    # Losing evidence must not silently release any part of the peak.
    fresh = current.attributed.get(row["token"], PeakBytes(0))
    return _maximum(PeakBytes(**row["remaining"]), _remaining(PeakBytes(**row["peak"]), fresh))


def _limits(policy):
    return {"total_bytes": policy.capacity_limit_bytes, "package_bytes": policy.package_limit_bytes,
            "evictable_cache_bytes": policy.evictable_cache_limit_bytes,
            "private_test_bytes": policy.private_test_limit_bytes}


def _blocked_growth(policy, current, active, kind, requested):
    if refusal := _blocked(current, kind):
        return refusal
    total = combine_peaks(_outstanding(current, row) for row in active)
    if kind in SMALL:
        rescue = sum(_outstanding(current, row).total_bytes for row in active if row["attempt"]["kind"] in SMALL)
        if requested.total_bytes + rescue + JOURNAL_BYTES > policy.recovery_reserve_bytes:
            return Wait("recovery-envelope")
        # Small emergency journals draw from the protected minimum. A prior
        # compiler commitment cannot make a bounded stop wait for that build.
        deficit = JOURNAL_BYTES + rescue + requested.total_bytes - current.available
    else:
        deficit = policy.min_free_bytes + total.total_bytes + requested.total_bytes - current.available
        for name, limit in _limits(policy).items():
            deficit = max(deficit, getattr(current.used, name) + getattr(total, name) + getattr(requested, name) - limit)
    if deficit > 0:
        return Wait("insufficient-capacity", deficit)
    if kind == "warm" and pressure(policy, current.used.total_bytes + total.total_bytes
                                   + requested.total_bytes)["suppress_optional_warming"]:
        return Wait("warming-suppressed")
    if kind == "maintenance":
        jobs = [row for row in active if row["attempt"]["kind"] == kind]
        if (not requested.io_bytes or len(jobs) >= policy.maintenance_parallelism or requested.io_bytes
                + sum(job["remaining"]["io_bytes"] for job in jobs) > policy.maintenance_io_bytes):
            return Wait("maintenance-budget")
    return None


def _check_active(grant, state):
    key = _request_id(grant.attempt, grant.generation)
    _check(grant.to_record() == state["active"].get(key), "stale or foreign disk grant")
    return key


def pending_for(domain, project, generation):
    """Snapshot for a successor with the same project lease on the same store."""
    _labels(project, generation)
    root = (domain.journal_root or SHARED_ROOT) / "maintenance-v1"
    if not (root / ("disk-budget-" + _digest(domain.filesystem_id) + ".json")).exists():
        return [], []
    with _transaction(domain) as state:
        def matching(kind):
            return [row for row in state[kind].values()
                    if row["generation"] == generation and row["attempt"]["group"] == project]
        return matching("active"), matching("waiting")


def parse_record(domain, document):
    """Validate persisted identity only. This never grants write authority."""
    try:
        grant = Grant(domain, Attempt(**document["attempt"]), document["generation"],
                      PeakBytes(**document["peak"]), PeakBytes(**document["remaining"]),
                      document["token"], document["revision"])
    except (KeyError, TypeError) as error:
        raise BudgetError("invalid disk grant") from error
    _check(document == grant.to_record(), "disk grant binding changed")
    return grant


def restore_grant(domain, document):
    """Rebind a known grant. This lookup never supersedes a live writer lease."""
    grant = parse_record(domain, document)
    with _transaction(domain) as state:
        _check_active(grant, state)
        current = domain.observe()
        _check(_blocked(current, grant.attempt.kind) is None
               and current.active_holders.get(grant.token) == grant.attempt.holder,
               "active writer lease has not been reverified")
    return grant


def withdraw(domain, attempt, generation):
    """Cancel only this authenticated caller's ungranted request, never a writer."""
    key = _request_id(attempt, generation)
    with _transaction(domain) as state:
        ticket = state["waiting"].get(key)
        _check(ticket is not None and ticket["attempt"] == asdict(attempt) and key not in state["active"],
               "not the owner of this waiting request")
        _check(_blocked(domain.observe(), "recovery") is None, "cannot journal queue withdrawal")
        del state["waiting"][key]


@contextmanager
def queue_owner():
    """Only ungranted FIFO requests use a process lifetime as liveness proof."""
    owner = {}
    try:
        yield owner
    finally:
        if "fd" in owner:
            os.close(owner["fd"])


def _slot(root, slot, pinned=None):
    import fcntl

    _check(type(slot) is int and 0 <= slot < MAX_ACTIVE, "invalid queue slot")
    path = root / f"waiter-{slot}.lock"
    flags = os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK
    fd = os.open(path, flags | (os.O_CREAT if pinned is None else 0), 0o600)
    try:
        info = os.fstat(fd)
        key = [slot, info.st_dev, info.st_ino]
        _check(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and os.path.samestat(info, path.lstat())
               and (pinned is None or key == pinned), "queue ownership changed")
        try:
            fcntl.flock(fd, fcntl.LOCK_NB | fcntl.LOCK_EX)
        except BlockingIOError:
            os.close(fd)
            return None
        return fd, key
    except BaseException:
        os.close(fd)
        raise


def _reap_waiters(root, waiting):
    # The global transaction serializes this recheck with conversion to a
    # durable grant. An active reservation is never tested for PID liveness.
    for key, ticket in list(waiting.items()):
        pin = ticket.get("owner")
        if pin is None:
            continue
        _check(isinstance(pin, list) and len(pin) == 3, "invalid queue owner")
        acquired = _slot(root, pin[0], pin)
        if acquired:
            os.close(acquired[0])
            del waiting[key]


def _pin_waiter(root, waiting, owner):
    if "fd" not in owner:
        taken = {record["owner"][0] for record in waiting.values() if "owner" in record}
        for index in range(MAX_ACTIVE):
            if index not in taken and (acquired := _slot(root, index)):
                owner.update(fd=acquired[0], pin=acquired[1])
                break
    _check("fd" in owner, "waiter slot unavailable")
    return owner["pin"]


def reserve(domain, attempt, generation, peak, *, owner=None) -> Grant | Wait:
    """Only a successful durable return allows the next bounded writer phase."""
    key = _request_id(attempt, generation)
    if refusal := _blocked(domain.observe(), attempt.kind):
        return refusal
    if attempt.kind not in SMALL:
        impossible = max(getattr(peak, name) - limit for name, limit in _limits(domain.policy).items())
        if impossible > 0:
            return Wait("exceeds-policy", impossible)
    try:
        if not _journal_room(domain.journal_root):
            return Wait("journal-unavailable")
    except OSError as error:
        raise BudgetError("managed package volume is unavailable") from error
    with _transaction(domain, bootstrap=True) as state:
        current = domain.observe()
        if refusal := _blocked(current, attempt.kind):
            return refusal
        active, waiting = state["active"], state["waiting"]
        root = (domain.journal_root or SHARED_ROOT) / "maintenance-v1"
        _reap_waiters(root, waiting)
        _check(key not in active and not any(closed["id"] == key for closed in state["closed"]),
               "duplicate attempt; recover its existing grant")
        if attempt.kind == "build" and attempt.shared_key and any(
                row["attempt"]["kind"] == "build" and row["attempt"]["shared_key"] == attempt.shared_key
                for row in active.values()):
            return Wait("producer-in-flight")
        queue = attempt.kind not in SMALL | {"warm", "maintenance"}
        ticket = waiting.get(key)
        if ticket is not None:
            _check(ticket.get("owner") == (owner or {}).get("pin"), "waiting owner changed")
            _check(ticket["attempt"] == asdict(attempt) and ticket["peak"] == asdict(peak),
                   "waiting operation changed identity")
        elif queue and len(waiting) >= MAX_ACTIVE:
            return Wait("queue-capacity")
        # Leave journal slots for bounded shutdown/recovery during saturation.
        if len(active) >= (MAX_ACTIVE if attempt.kind in SMALL else MAX_ACTIVE - 3):
            return Wait("grant-capacity")
        if queue and waiting and min(waiting, key=lambda item: waiting[item]["order"]) != key:
            refusal = Wait("older-waiter")
        else:
            refusal = _blocked_growth(domain.policy, current, list(active.values()), attempt.kind, peak)
        if refusal:
            if queue:
                ticket = waiting.setdefault(key, {"order": state["revision"] + 1, "since": time.time_ns(),
                    "attempt": asdict(attempt), "generation": generation, "peak": asdict(peak)})
                if owner is not None:
                    ticket["owner"] = _pin_waiter(root, waiting, owner)
                return Wait(refusal.reason, refusal.deficit_bytes, ticket["since"])
            return refusal
        waiting.pop(key, None)
        grant = Grant(domain, attempt, generation, peak, peak, secrets.token_hex(32), 1)
        active[key] = grant.to_record()
        return grant


def checkpoint(grant, observed, *, peak=None) -> Grant | Wait:
    """Re-evaluate before work continues. Requested growth can only increase."""
    domain = grant.domain
    with _transaction(domain) as state:
        key = _check_active(grant, state)
        current = domain.observe()
        _check(isinstance(observed, PeakBytes), "invalid growth observation")
        requested = grant.peak if peak is None else _maximum(grant.peak, peak)
        confirmed = current.attributed.get(grant.token)
        high = _maximum(observed, confirmed) if confirmed else observed
        if any(getattr(high, name) > getattr(requested, name) for name in DIMENSIONS[:-1]):
            return Wait("peak-exceeded")
        credit = observed if confirmed == observed else PeakBytes(0)
        remaining = _remaining(requested, credit)
        others = [row for other, row in state["active"].items() if other != key]
        if refusal := _blocked_growth(domain.policy, current, others, grant.attempt.kind, remaining):
            return refusal
        updated = Grant(domain, grant.attempt, grant.generation, requested, remaining,
                        grant.token, grant.revision + 1)
        state["active"][key] = updated.to_record()
        return updated


def settle(grant, terminal_proof):
    """An authenticated terminal receipt must still match the engine's fresh observation."""
    domain = grant.domain
    with _transaction(domain) as state:
        key = _request_id(grant.attempt, grant.generation)
        proof = terminal_proof
        _check(isinstance(proof, TerminalProof) and proof.token == grant.token
               and type(proof.revision) is int and proof.revision == grant.revision
               and proof.state in {"succeeded", "failed", "cancelled"}
               and proof.engine_terminal is True and proof.builder_terminal is True
               and proof.leases_rechecked is True and isinstance(proof.receipt_sha256, str)
               and HEX.fullmatch(proof.receipt_sha256), "incomplete engine or lease evidence")
        closed = {"id": key, "grant_sha256": _digest(grant.to_record()), "terminal": asdict(proof)}
        previous = next((item for item in state["closed"] if item["id"] == key), None)
        if previous is not None:
            _check(previous == closed, "conflicting duplicate settlement")
            return closed
        _check_active(grant, state)
        current = domain.observe()
        _check(_blocked(current, "recovery") is None and current.terminals.get(grant.token) == proof,
               "terminal evidence is no longer verified")
        del state["active"][key]
        state["closed"] = [*state["closed"], closed][-MAX_HISTORY:]
        return closed


def inspect_budget(domain):
    with _transaction(domain) as state:
        current = domain.observe()
        by_phase = {}
        for row in state["active"].values():
            phase = row["attempt"]["phase"]
            by_phase[phase] = by_phase.get(phase, 0) + _outstanding(current, row).total_bytes
        return {**domain.binding(), "revision": state["revision"], "active": len(state["active"]),
                "waiting": len(state["waiting"]), "closed": len(state["closed"]),
                "available_bytes": current.available, "parent_free_bytes": current.parent_free_bytes,
                "min_free_bytes": domain.policy.min_free_bytes,
                "outstanding_by_phase": by_phase, "outstanding_bytes": sum(by_phase.values())}
