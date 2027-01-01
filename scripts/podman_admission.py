"""Admission for cooperating rootless Podman writers on one Linux filesystem.

Only the coordinator volume is host-accessible. It contains no package, control,
user or build files. No engine request or Windows process runs under the lock.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from functools import lru_cache
import hashlib
import json
import os
from pathlib import Path
import re
import time

import docker_disk_budget as disk
from docker_dev_host import podman_socket
from docker_engine_inventory import _capture, _digest, _json, _podman_store, _socket_identity
from fullmag_storage import storage_dotenv

GIB = 1024**3
LABEL = "com.fullmag.storage.coordinator"
# Conservative simultaneous growth, including staging, target, private tests,
# frontend and logs. These are admission envelopes, not filesystem quotas.
PROFILES = {
    "development": ("build", 56), "iteration": ("build", 56),
    "resume": ("build", 56), "recovery-build": ("build", 56),
    "recreate-services": ("build", 56), "activation": ("build", 56),
    "succeeded-namespace-recreate": ("build", 56), "succeeded-namespace-resume": ("build", 56),
    "claimed-runtime-checks": ("test", 32), "verification": ("test", 32), "browser-qa": ("test", 16),
    "nf-scientific": ("test", 32), "boris-reference": ("test", 32),
    "gsg-reference": ("test", 32), "gsg-mesh-preparation": ("test", 32),
    "frontend-checks": ("frontend", 12), "frontend-recovery": ("frontend", 12), "helper-pull": ("pull", 24),
    "recovery-promotion": ("restore", 16), "package-recovery": ("restore", 16),
    "isolated-session-snapshot": ("restore", 1), "snapshot-control-prepare": ("restore", 1),
    "succeeded-namespace-layer-snapshot": ("restore", 16),
    "succeeded-namespace-snapshot": ("restore", 1), "succeeded-namespace-native": ("restore", 1),
    "cache-maintenance": ("maintenance", 1), "cache-retirement": ("recovery", 1),
}
IMAGES = {"toolchain", "image-dev", "image-backend"}
IMAGE_MISS_PROFILE = ("build", 80)

# These paths journal metadata, stop/drain or reconcile retained state.
# A stop must remain possible under pressure. Require explicit review of
# every new BuildControl phase instead of treating typos as zero growth.
CONTROL_ONLY = frozenset("""
api-exit-stop api-exit-stop-preview cancel-failed-no-spawn candidate-history capture-failure-reconcile
claimed-interruption-collect claimed-interruption-complete claimed-interruption-prepare
claimed-interruption-request-collect claimed-interruption-verify-prepare
cold-stored-budget-stop cold-stored-budget-stop-preview console-shutdown container-recovery-preparation
drained-writer-stop drained-writer-stop-preview group-ledger-bootstrap group-ledger-finish
group-ledger-promote group-ledger-relocation group-ledger-relocation-inspect host-device-reattest
linux-host-readmission observed-exit-settle observed-exit-verify pending-recovery-candidate
pending-recovery-publication pre-ack-retry pre-api-capture-checkpoint pre-api-finalization preclaim-cancellation
preowner-drained-stop preowner-drained-stop-preview preowner-policy-stop preowner-policy-stop-preview
preowner-probe-stop preowner-probe-stop-preview retire-empty-capture startup-diagnostic-stop
startup-diagnostic-stop-preview startup-recovery-stop startup-recovery-stop-preview stop-bootstrap
stop-bootstrap-frontend stop-diagnostic stop-diagnostic-preview stop-empty-api-abort stop-failed-runtime
stop-fenced-idle stop-linux-oom-ready stop-scheduler-timeout stop-unadmitted succeeded-namespace-preview
succeeded-namespace-retirement succeeded-namespace-stop
""".split())


def identity(path):
    info = path.stat()
    return info.st_dev, info.st_ino


def _require(condition, detail):
    if not condition:
        raise disk.BudgetError(detail)


@lru_cache(maxsize=1)
def _parent():
    if "microsoft" not in Path("/proc/sys/kernel/osrelease").read_text().lower():
        return None
    # Derive the backing drive from this distribution, never from a guessed C:.
    distro = os.getenv("WSL_DISTRO_NAME", "")
    _require(re.fullmatch(r"[a-zA-Z0-9._-]+", distro), "cannot identify WSL distribution")
    query = r'''$ErrorActionPreference="Stop"
$d=@(Get-ChildItem HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss |
 Get-ItemProperty | Where-Object { $_.DistributionName -ceq "DISTRO" })
if($d.Count -ne 1){throw "distribution ambiguous"}
$p=$d[0].BasePath -replace "^\\\\\?\\",""
if(!(Test-Path -LiteralPath (Join-Path $p "ext4.vhdx") -PathType Leaf)){throw "no VHDX"}
[System.IO.Path]::GetPathRoot($p)'''.replace("DISTRO", distro)
    drive = _capture(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", query]).strip()
    _require(re.fullmatch(r"[A-Za-z]:\\", drive), "unverified WSL parent drive")
    path = Path("/mnt") / drive[0].lower()
    mount = _capture(["findmnt", "-rn", "-o", "TARGET,SOURCE,FSTYPE", "--target", str(path)]).split()
    _require(len(mount) == 3 and mount[0] == str(path) and mount[1].lower() in
             {drive.lower(), drive[:2].lower() + r"\x5c"} and mount[2] in {"9p", "drvfs"},
             "unverified WSL parent mount")
    return path, identity(path)


def _store(endpoint):
    argv = ["podman", "--remote", "--url", endpoint]
    info = _json([*argv, "info", "--format", "json"])
    store = info["store"]
    graph, volumes = Path(store["graphRoot"]), Path(store["volumePath"])
    _require(info["host"]["security"]["rootless"] is True and graph.resolve(strict=True) == graph
             and volumes == graph / "volumes" and volumes.resolve(strict=True) == volumes
             and graph.stat().st_dev == volumes.stat().st_dev, "unverified Podman volume filesystem")
    return argv, graph, _podman_store(str(graph)).removeprefix("podman-v1-")


def metadata_volume(binding, role, *, create):
    """Select the main checkout's coordinator even for an isolated graph."""
    _require(binding.engine == "podman" and role in {"disk-budget", "disk-watch", "control-archive"}, "invalid storage role")
    socket = podman_socket(storage_dotenv(binding.main_checkout))
    pinned = _socket_identity(socket, podman=True)
    endpoint = "unix://" + str(socket)
    if endpoint == binding.endpoint:
        argv, graph, store_id = _store(endpoint)
        selected, selected_id = graph, store_id
    else:
        with ThreadPoolExecutor(max_workers=1) as pool:
            other = pool.submit(_store, binding.endpoint)
            argv, graph, store_id = _store(endpoint)
            _, selected, selected_id = other.result()
    _require(binding.store_sha256 == selected_id and graph.stat().st_dev == selected.stat().st_dev,
             "Podman graph outside the coordinator domain")
    filesystem = _capture(["findmnt", "-rn", "-o", "UUID", "--target", str(graph)]).strip()
    _require(re.fullmatch(r"[a-fA-F0-9][a-fA-F0-9-]+", filesystem), "missing coordinator filesystem UUID")
    key = _digest("v1", filesystem, os.getuid())
    name = f"fullmag-shared-{role}-v1-{key[:24]}"
    label = role + "-v1-" + key
    names = _capture([*argv, "volume", "ls", "--format", "{{.Name}}"]).splitlines()
    if name not in names:
        # The selected graph may have changed while the coordinator replied.
        binding.recheck()
        if endpoint != binding.endpoint:
            _require(_store(endpoint) == (argv, graph, store_id), "coordinator store changed")
        _require(_socket_identity(socket, podman=True) == pinned, "coordinator endpoint replaced")
        if not create:
            return None
        _capture([*argv, "volume", "create", "--ignore", "--driver", "local", "--label",
                  f"{LABEL}={label}", name])
    rows = _json([*argv, "volume", "inspect", name])
    path = graph / "volumes" / name / "_data"
    _require(len(rows) == 1 and all(rows[0].get(k) == v for k, v in {
        "Name": name, "Driver": "local", "Scope": "local", "Labels": {LABEL: label},
        "Options": {}, "Mountpoint": str(path), "MountCount": 0}.items())
        and path.resolve(strict=True) == path and path.is_dir() and path.stat().st_uid == os.getuid()
        and path.stat().st_dev == graph.stat().st_dev and not os.path.ismount(path)
        and _socket_identity(socket, podman=True) == pinned, "unsafe coordinator volume")
    binding.recheck()
    return path, store_id, key, selected


def _parent_available_bytes(parent):
    drive, pinned = parent
    _require(identity(drive) == pinned, "WSL parent mount changed")
    outer = os.statvfs(drive)
    _require(identity(drive) == pinned and outer.f_frsize > 0 and outer.f_bavail >= 0,
             "unverified WSL parent capacity")
    return outer.f_frsize * outer.f_bavail


def coordinator(binding, *, create=True):
    volume = metadata_volume(binding, "disk-budget", create=create)
    if volume is None:
        return None, None
    path, store_id, key, graph = volume
    parent = _parent()
    if parent:
        _require(graph.stat().st_dev == Path("/").stat().st_dev, "WSL backing disk not verified")
    scene = identity(graph)
    fs = os.statvfs(graph)
    capacity = fs.f_frsize * fs.f_blocks
    limit = capacity - disk.MIN_FREE_BUILD_BYTES
    policy = disk.Policy(limit, limit, limit, limit, disk.MIN_FREE_BUILD_BYTES, 2 * GIB, 1, GIB)
    terminals = {}

    def observe():
        _require(identity(graph) == scene, "graph changed")
        current = os.statvfs(graph)
        free = current.f_frsize * current.f_bavail
        _require(current.f_frsize * current.f_blocks == capacity and 0 <= free <= capacity,
                 "filesystem capacity changed")
        parent_free = _parent_available_bytes(parent) if parent else None
        # Unknown attribution never earns credit against previous grants.
        used = capacity - free
        return disk.Capacity(free, current.f_favail, disk.PeakBytes(used, used, used, used),
                             "single-domain", True, True, parent_required=bool(parent),
                             parent_free_bytes=parent_free, terminals=terminals)

    return disk.Domain(f"podman-rootless-{os.getuid()}", store_id, key, policy, observe,
                       journal_root=path, journal_identity=identity(path), uuid_bound=True), terminals


def _admit(domain, attempt, peak, timeout, generation):
    with disk.queue_owner() as owner:
        return _wait(domain, attempt, peak, timeout, generation, owner)


def _wait(domain, attempt, peak, timeout, generation, owner):
    deadline = time.monotonic() + timeout
    queued = False
    try:
        while True:
            result = disk.reserve(domain, attempt, generation, peak, owner=owner)
            if isinstance(result, disk.Grant):
                queued = False
                return result
            queued |= result.queued_since_ns is not None
            if not queued or time.monotonic() >= deadline:
                raise disk.BudgetError(f"Podman reservation denied ({result.reason}, deficit {result.deficit_bytes} B)")
            time.sleep(0.25)
    finally:
        if queued:
            disk.withdraw(domain, attempt, generation)


def _helpers(binding):
    rows = _capture(binding.argv("ps", "--all", "--no-trunc", "--format", "{{.ID}} {{.Names}}"))
    found = set()
    for line in rows.splitlines():
        ident, space, names = line.partition(" ")
        _require(space and names and re.fullmatch("[a-f0-9]{64}", ident), "invalid helper inventory")
        found.add(ident)
        found.update(names.split(","))
    return found


RECEIPT_FIELDS = {"disk_helper_id", "disk_reservation", "disk_dispatch_confirmed"}


def validate_reservation(binding, receipt, *, running=False):
    """Authenticate optional Podman metadata without granting any new write authority."""
    present = RECEIPT_FIELDS.intersection(receipt)
    if not present:
        return
    _require(binding is not None and binding.engine == "podman", "reservation requires a pinned Podman store")
    expected = RECEIPT_FIELDS - {"disk_dispatch_confirmed"} if running else RECEIPT_FIELDS
    _require(present == expected and (running or receipt["disk_dispatch_confirmed"] is True),
             "incomplete Podman dispatch proof")
    domain, _ = coordinator(binding, create=False)
    _require(domain is not None, "reservation domain unavailable")
    helper = receipt["disk_helper_id"]
    grant = disk.parse_record(domain, receipt["disk_reservation"])
    phase = receipt["phase"]
    if phase in IMAGES:
        _require(receipt.get("cache_hit") is False, "image dispatch requires an explicit cache miss")
        kind, size = IMAGE_MISS_PROFILE
    else:
        _require(phase in PROFILES, "unknown reservation phase")
        kind, size = PROFILES[phase]
    peak = disk.PeakBytes(size * GIB, package_bytes=size * GIB if kind == "build" else 0,
                          private_test_bytes=size * GIB if kind == "test" else 0)
    _require(isinstance(helper, str) and re.fullmatch("[a-f0-9]{64}", helper)
             and receipt.get("helper_container") == "fullmag-control-" + receipt["attempt"]
             and grant.generation == binding.store_sha256
             and grant.attempt == disk.Attempt(receipt["attempt"], receipt["compose_project"],
                                               _digest(binding.store_sha256, helper), phase, kind)
             and isinstance(grant.token, str) and re.fullmatch("[a-f0-9]{64}", grant.token)
             and type(grant.revision) is int and grant.revision > 0
             and grant.peak == peak and grant.remaining == peak, "reservation differs from the original operation")
    if running:
        active, _ = disk.pending_for(domain, receipt["compose_project"], binding.store_sha256)
        _require(grant.to_record() in active, "interrupted reservation is not active")


def recover(binding, domain, terminals, control, operation):
    """Close the crash window after terminal.json and before journal settlement."""
    _require(control._active_operation is operation and operation.get("lease_ready") is True
             and operation.get("writer_lease"), "recovery requires the successor control lease")
    active, waiting = disk.pending_for(domain, control.project, binding.store_sha256)
    if not active and not waiting:
        return
    helpers = _helpers(binding)
    for row in active:
        grant = disk.parse_record(domain, row)
        attempt = grant.attempt
        name = "fullmag-control-" + attempt.attempt_id
        if name in helpers or attempt.phase in {"helper-pull", "frontend-checks"}:
            continue
        path = f"{attempt.phase}/attempts/{attempt.attempt_id}/terminal.json"
        terminal = control.read(path, optional=True)
        if (not isinstance(terminal, dict) or terminal.get("disk_reservation") != row
                or terminal.get("schema") != "fullmag.docker-build-operation.v1"
                or terminal.get("state") not in {"succeeded", "failed-confirmed"}
                or terminal.get("disk_dispatch_confirmed") is not True
                or terminal.get("helper_container") != name or terminal.get("control_volume") != control.volume):
            continue
        helper = terminal.get("disk_helper_id")
        if (not isinstance(helper, str) or not re.fullmatch("[a-f0-9]{64}", helper)
                or helper in helpers or _digest(binding.store_sha256, helper) != attempt.holder):
            continue
        op = dict(daemon_pending=False, disk_grant=grant, disk_terminals=terminals,
                  helper_container_id=helper, receipt=terminal)
        finish(binding, op, terminal)
    for row in waiting:
        if "owner" in row:
            continue
        attempt = disk.Attempt(**row["attempt"])
        if attempt.phase != "helper-pull" and "fullmag-control-" + attempt.attempt_id not in helpers:
            binding.recheck()
            disk.withdraw(domain, attempt, row["generation"])


def begin(binding, operation, *, control=None, image_miss=False, timeout=15, accounting=None):
    if binding is None or binding.engine != "podman":
        return
    receipt = operation["receipt"]
    phase = receipt["phase"]
    profile = IMAGE_MISS_PROFILE if image_miss and phase in IMAGES else PROFILES.get(phase)
    if not profile:
        _require(phase in CONTROL_ONLY or phase in IMAGES, "unclassified Podman writer")
        return
    _require("disk_grant" not in operation, "duplicate reservation")
    kind, size = profile
    domain, terminals = accounting or coordinator(binding)
    if phase == "cache-maintenance":
        # A private copy may transiently contain both representations of
        # the 6.43 GB measured package. It cannot consume the recovery pool.
        if receipt.get("inputs", {}).get("trial_profile") is not None:
            kind, size = "test", 16
        elif domain.observe().available < domain.policy.min_free_bytes + GIB:
            kind = "recovery"
    if control is not None:
        recover(binding, domain, terminals, control, operation)
    holder = _digest(binding.store_sha256, operation["helper_container_id"])
    shared_key = operation["helper_container_id"] if phase == "helper-pull" else ""
    attempt = disk.Attempt(receipt["attempt"], receipt["compose_project"], holder, phase, kind, shared_key)
    growth = size * GIB
    if phase == "isolated-session-snapshot":
        copy_bytes = receipt.get("inputs", {}).get("copy_bytes")
        _require(type(copy_bytes) is int and copy_bytes >= 0, "missing snapshot size inventory")
        growth += copy_bytes
    peak = disk.PeakBytes(growth, package_bytes=size * GIB if kind == "build" else 0,
                          private_test_bytes=size * GIB if kind == "test" else 0,
                          io_bytes=GIB if kind == "maintenance" else 0)
    if domain.observe().free_inodes < 1024:
        raise disk.BudgetError("insufficient free inodes for Podman dispatch")
    generation = binding.store_sha256
    grant = _admit(domain, attempt, peak, timeout, generation)
    receipt["disk_helper_id"] = operation["helper_container_id"]
    operation.update(disk_grant=grant, disk_terminals=terminals)
    receipt["disk_reservation"] = grant.to_record()


def recheck(operation):
    grant = operation.get("disk_grant")
    if grant is None:
        return
    updated = disk.checkpoint(grant, disk.PeakBytes(0))
    if isinstance(updated, disk.Wait):
        raise disk.BudgetError("cannot dispatch Podman writer (" + updated.reason + ")")
    operation["disk_grant"] = updated
    operation["receipt"]["disk_reservation"] = updated.to_record()


def finish(binding, operation, terminal):
    """Called after the logger confirms durable terminal and lease release."""
    grant = operation["disk_grant"]
    receipt = operation["receipt"]
    _require(not operation["daemon_pending"] and not operation.get("disk_producer_pending") and terminal == receipt
             and terminal.get("disk_reservation") == grant.to_record()
             and terminal.get("state") in {"succeeded", "failed-confirmed"}
             and terminal["compose_project"] == grant.attempt.group
             and terminal["attempt"] == grant.attempt.attempt_id and terminal["phase"] == grant.attempt.phase
             and grant.attempt.holder == _digest(binding.store_sha256, operation["helper_container_id"]),
             "Podman outcome uncertain, retaining reservation")
    binding.recheck()
    digest = hashlib.sha256(json.dumps(terminal, sort_keys=True, separators=(",", ":"),
                                       ensure_ascii=False, allow_nan=False).encode() + b"\n").hexdigest()
    proof = disk.TerminalProof(grant.token, grant.revision,
                               "succeeded" if terminal["state"] == "succeeded" else "failed",
                               digest, engine_terminal=operation["daemon_pending"] is False,
                               builder_terminal=not operation.get("disk_producer_pending"),
                               leases_rechecked=terminal.get("disk_dispatch_confirmed") is True
                               or operation.get("pull_lock_held") is True)
    operation["disk_terminals"][grant.token] = proof
    disk.settle(grant, proof)


@contextmanager
def _pull_lock(domain):
    """Cold bootstrap only. Distinct from the short budget transaction lock."""
    import fcntl

    fd = os.open(domain.journal_root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_NB | fcntl.LOCK_EX)
        except BlockingIOError as error:
            raise disk.BudgetError("cold helper pull already active") from error
        info = os.fstat(fd)
        _require((info.st_dev, info.st_ino) == domain.journal_identity, "changed helper pull lock")
        yield
    finally:
        os.close(fd)


def _installed(helper):
    from docker_build_control import docker_capture
    result = docker_capture("image", "inspect", helper, allow_failure=True)
    if result.returncode:
        return None
    images = json.loads(result.stdout)
    digest = helper.split("@sha256:")[1]
    _require(len(images) == 1 and re.fullmatch("sha256:[0-9a-f]{64}", images[0]["Id"])
             and any(value.endswith("@sha256:" + digest) for value in (images[0].get("RepoDigests") or ())),
             "cold pull has no pinned local image")
    return images[0]["Id"]


def _recover_locked(binding, project, helper, accounting):
    domain, terminals = accounting
    active, _ = disk.pending_for(domain, project, binding.store_sha256)
    digest = helper.split("@sha256:")[1]
    for row in active:
        grant = disk.parse_record(domain, row)
        attempt = grant.attempt
        if attempt.phase != "helper-pull" or attempt.shared_key != digest:
            continue
        _require(attempt.holder == _digest(binding.store_sha256, digest) and grant.revision in (1, 2),
                 "unknown pull identity or revision")
        # Revision 1 predates the durable dispatch checkpoint. The same lock
        # fences all dispatchers. Revision 2 may outlive the client.
        installed = _installed(helper) if grant.revision == 2 else None
        _require(grant.revision == 1 or installed is not None, "previous helper pull remains unconfirmed")
        receipt = dict(phase="helper-pull", attempt=attempt.attempt_id, compose_project=project,
                       disk_reservation=row, state="succeeded" if installed else "failed-confirmed",
                       outcome="pinned-image" if installed else "never-dispatched", image_id=installed)
        op = dict(daemon_pending=False, disk_grant=grant, disk_terminals=terminals,
                  helper_container_id=digest, pull_lock_held=True, receipt=receipt)
        finish(binding, op, receipt)


def recover_pull(binding, project, helper):
    accounting = coordinator(binding, create=False)
    domain = accounting[0]
    if domain and any(row["attempt"]["phase"] == "helper-pull"
                      for row in disk.pending_for(domain, project, binding.store_sha256)[0]):
        with _pull_lock(domain):
            _recover_locked(binding, project, helper, accounting)


def pull(binding, project, helper, spec):
    """A missing client alone cannot settle a dispatched cold pull."""
    import uuid
    from docker_build_control import BuildControlError, compose_capture

    receipt = dict(phase="helper-pull", attempt=uuid.uuid4().hex, compose_project=project, image=helper)
    op = dict(receipt=receipt, helper_container_id=helper.split("@sha256:")[1], daemon_pending=True)
    try:
        accounting = coordinator(binding)
        with _pull_lock(accounting[0]):
            _recover_locked(binding, project, helper, accounting)
            if _installed(helper):
                return
            op["pull_lock_held"] = True
            begin(binding, op, accounting=accounting)
            recheck(op)
            compose_capture(spec, "pull", "build-control", timeout=1800)
            image = _installed(helper)
            _require(image, "helper absent after pull")
            receipt.update(state="succeeded", image_id=image)
            op["daemon_pending"] = False
            finish(binding, op, receipt)
    except (RuntimeError, OSError, ValueError) as error:
        raise BuildControlError(f"Podman cold pull not confirmed. {error}") from error


def effective_capacity(binding, graph):
    """Read-only preflight for slot allocation. No implicit coordinator creation."""
    domain, _ = coordinator(binding, create=False)
    if domain is None:
        parent = _parent()
        if parent is None:
            return graph
        # A first preflight cannot create a journal just to measure the VHDX host.
        _, selected, store_id = _store(binding.endpoint)
        _require(store_id == binding.store_sha256 and selected.stat().st_dev == Path("/").stat().st_dev,
                 "WSL backing disk not verified")
        parent_free = _parent_available_bytes(parent)
        binding.recheck()
        return dict(graph, available_bytes=min(graph["available_bytes"], parent_free))
    if not (domain.journal_root / "maintenance-v1").exists():
        return dict(graph, available_bytes=min(graph["available_bytes"], domain.observe().available))
    ledger = disk.inspect_budget(domain)
    available = min(ledger["available_bytes"], graph["available_bytes"])
    return dict(graph, available_bytes=max(0, available - ledger["outstanding_bytes"]),
                reservations=ledger)
