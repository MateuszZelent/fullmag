"""Explicit, reusable CPU MPI reservations through the local MicroLab gateway."""
from __future__ import annotations

from contextlib import closing, contextmanager
import math
import os
from pathlib import Path
import time
import warnings
from uuid import uuid4

from fullmag.client._transport import HttpTransport
from fullmag.client.errors import ApiError

from .microlab_cpu_mpi import _MODES, _canonical, _checked_reservation, _plan
from .microlab_mpi_solve import _layout, _uuid
from .microlab_pool import MicroLabPool, MicroLabPoolError
from .remote_engine_mpi import (
    _Checkpoint, _confirm_placement, _confirm_status_placement, _intent, _owner, _placement,
    _preflight, _release, _solve, _with_outputs, _PlacementCancelled, _WAITING, _TERMINAL,
)


@contextmanager
def _exclusive(ledger):
    # A process dying while holding the lock releases it. The durable records
    # still prevent a second solve or release after an unconfirmed submission.
    try:
        import fcntl
    except ImportError as exc:
        raise MicroLabPoolError("Reusable MPI checkpoints require POSIX file locking.") from exc
    fd = os.open(ledger.path / ".lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as exc:
            raise MicroLabPoolError("This MPI reservation is in use by another process.") from exc
        yield
    finally:
        os.close(fd)


def _solve_record(ledger, expected):
    record = ledger.read("solve-request.json")
    if record is None:
        if any(p.name != ".lock" for p in ledger.path.iterdir()):
            raise MicroLabPoolError("Missing solve request in a nonempty checkpoint.")
        return None
    if (set(record) != set(expected) | {"solve_id"} or not _uuid(record.get("solve_id"))
            or _canonical({k: record.get(k) for k in expected}) != _canonical(expected)):
        raise MicroLabPoolError("The solve checkpoint belongs to a different request.")
    return record


def _pending_status_only(ledger, request, *, solve_root=None, require_root=False):
    """A reopened expired reservation may only read a recorded Solve identity."""
    pending = []
    for path in ledger.path.glob("active-*.json"):
        index = path.stem.removeprefix("active-")
        if not index.isdigit() or str(int(index)) != index:
            raise MicroLabPoolError("Invalid MPI worker slot.")
        if ledger.read(f"done-{index}.json") is None:
            pending.append(index)
    if len(pending) > 1:
        raise MicroLabPoolError("Multiple unconfirmed MPI worker slots.")
    if not pending:
        return False
    active = ledger.read(f"active-{pending[0]}.json")
    if (set(active or {}) != {"checkpoint"} or not isinstance(active["checkpoint"], str)
            or not Path(active["checkpoint"]).is_absolute()):
        raise MicroLabPoolError("Invalid MPI worker slot.")
    path = Path(active["checkpoint"])
    if require_root:
        _check_study_solve_path(path, solve_root)
    if path == ledger.path.absolute() or not path.is_dir() or path.is_symlink():
        raise MicroLabPoolError("Missing or unsafe MPI solve checkpoint.")
    solve = _Checkpoint(path)
    record = solve.read("solve-request.json")
    if record is None:
        return False  # No Solve could have been submitted from this checkpoint.
    model = record.get("model")
    if (not isinstance(model, dict) or model.get("schema") not in
            ("fullmag.cpu_mpi.box.v1", "fullmag.cpu_mpi.model.v2")
            or (model["schema"] == "fullmag.cpu_mpi.model.v2" and request["model_version"] != 2)):
        raise MicroLabPoolError("Invalid MPI solve model in checkpoint.")
    record = _solve_record(solve, dict(model=model, request_id=request["request_id"], owner=request["owner"]))
    submission = solve.read("submission.json")
    if submission is None:
        return False
    placement = ledger.read("placement.json")
    if not placement:
        raise MicroLabPoolError("Missing original MPI placement.")
    identity, _, _ = _layout(request["request_id"], placement["reservations"][0],
                              record["solve_id"], placement)
    if _canonical(submission) != _canonical(identity):
        raise MicroLabPoolError("Cannot verify the original MPI submission.")
    return True


def _scoped_study(client):
    scope = getattr(client, "_scoped_mpi_bridge", False)
    workspace = client.workspace_project_id
    policy = client._synced_policy
    return (scope is True and isinstance(workspace, str) and bool(workspace.strip())
            and isinstance(policy, dict) and policy.get("stage_override_session_id") == workspace)


def _study_compute_duration(client):
    # The on-demand allocation uses the Compute time limit in whole minutes.
    parts = client.per_compute_time_limit.split(":")
    if len(parts) != 3 or not all(part.isdigit() for part in parts):
        raise ValueError("Invalid CPU MPI time limit.")
    hours, minutes, seconds = map(int, parts)
    duration = hours * 60 + minutes
    if seconds or minutes >= 60 or not 1 <= duration <= 10080:
        raise ValueError("CPU MPI requires a positive whole-minute time limit of at most 168 hours.")
    return duration


def _check_study_solve_path(path, root):
    if root is None:
        raise MicroLabPoolError("Missing pinned Study solve path.")
    root = Path(root)
    if (not root.is_absolute() or path != root or not root.is_dir()
            or root.resolve(strict=True) != root):
        raise MicroLabPoolError("The active MPI solve is outside the pinned Study path.")


def _unsubmitted_study_slot(ledger, request, index, root):
    """An active slot can be abandoned only before submission under the lease lock."""
    active = ledger.read(f"active-{index}.json")
    if (set(active or {}) != {"checkpoint"} or not isinstance(active["checkpoint"], str)
            or not Path(active["checkpoint"]).is_absolute()):
        raise MicroLabPoolError("Invalid active MPI solve checkpoint.")
    path = Path(active["checkpoint"])
    _check_study_solve_path(path, root)
    solve = _Checkpoint(path)
    record = solve.read("solve-request.json")
    model = (record or {}).get("model")
    if (not isinstance(model, dict) or model.get("schema") not in
            ("fullmag.cpu_mpi.box.v1", "fullmag.cpu_mpi.model.v2")
            or (model["schema"] == "fullmag.cpu_mpi.model.v2" and request["model_version"] != 2)):
        raise MicroLabPoolError("Invalid pinned MPI solve request.")
    _solve_record(solve, dict(model=model, request_id=request["request_id"], owner=request["owner"]))
    if solve.read("submission.json") is not None or solve.read("result.json") is not None:
        raise MicroLabPoolError("Resume the unconfirmed solve before releasing this reservation.")


class MpiReservation:
    """Reserve once, run sequential solves, and explicitly release the allocation.

    Reopen the same private checkpoint after an interruption. If a solve is
    unconfirmed, resume it with its original solve checkpoint before releasing.
    """

    def __init__(self, client, mode: str, checkpoint: Path, duration, model_version: int | None):
        from .remote_engine import parse_reserved_duration_minutes

        if mode not in _MODES or (mode == "pcss_per_compute" and not _scoped_study(client)):
            raise ValueError("Select a reusable MicroLab mode. Use compute() for pcss_per_compute.")
        if model_version is not None and (type(model_version) is not int or model_version not in (1, 2)):
            raise ValueError("model_version must be 1 or 2.")
        self.model_version = model_version
        self.client = client
        self.mode = mode
        self.path = checkpoint
        if mode == "pcss_per_compute":
            expected_duration = _study_compute_duration(client)
            if duration is not None and (type(duration) is not int or duration != expected_duration):
                raise ValueError("The study reservation duration must match the Compute time limit in minutes.")
            self.duration = expected_duration
        else:
            self.duration = parse_reserved_duration_minutes(
                client.reserved_duration_minutes if duration is None else duration)
        self.ledger = None
        self.request = None
        self.placement = None
        self.cancelled = False
        self.released = False
        self._study_cancelled = None
        self._study_solve_root = None

    def _spec(self):
        c = self.client
        allocation = c.cpu_mpi_allocation()
        policy = c._synced_policy
        scoped = _scoped_study(c)
        if self.mode == "pcss_per_compute" and (not scoped or self.duration != _study_compute_duration(c)):
            raise MicroLabPoolError("The private Study scope or Compute duration changed.")
        if (not allocation or not policy or (c.workspace_project_id and not scoped)
                or c.output_directory or c._active_reservation):
            raise MicroLabPoolError("Configure and sync a standalone CPU MPI engine before reserving.")
        if scoped and self.mode != (c.cpu_mpi.get("mode") or c.routing.resolve("run")):
            raise MicroLabPoolError("The study reservation mode differs from the Compute policy.")
        defaults = policy.get("pcss_defaults") or {}
        expected = dict(project_id=c.project_id, partition=c.partition, cpu_mpi=c.cpu_mpi,
                        requested_device="cpu", num_cpus=c.num_cpus, memory_gb=c.memory_gb,
                        per_compute_time_limit=c.per_compute_time_limit)
        if any(_canonical(defaults.get(k)) != _canonical(v) for k, v in expected.items()):
            raise MicroLabPoolError("Remote Engine configuration changed. Call sync_policy again.")
        spec = dict(mode=self.mode, project_id=c.project_id, partition=c.partition,
                    num_gpus=0, allocation=allocation, max_workers=1)
        return spec, _plan(spec)

    def _io(self, timeout_s, interval):
        if any(type(x) not in (int, float) or not math.isfinite(x) or x <= 0
               for x in (timeout_s, interval)):
            raise ValueError("Use positive finite timeouts and polling intervals.")
        transport = self.client._require_transport()
        handle = self.client._resolved_handle
        if not handle:
            raise MicroLabPoolError("An active MicroLab session is required.")
        deadline = time.monotonic() + timeout_s

        def remaining():
            left = deadline - time.monotonic()
            if left <= 0:
                raise TimeoutError("Resume the MPI reservation with the same checkpoint.")
            return left

        def send(body):
            remaining()
            if body["operation"] in ("reserve_cpu_mpi", "stage_cpu_mpi_model", "solve_cpu_mpi", "release_cpu_mpi"):
                with closing(HttpTransport(transport.base_url, timeout=transport.timeout,
                                           token=transport.token, retry_budget_s=0)) as once:
                    return MicroLabPool._send_queue_with_transport(once, handle, body, max_attempts=1)
            return MicroLabPool._send_queue_with_transport(transport, handle, body, max_attempts=1)

        def pause():
            time.sleep(min(interval, remaining()))
            remaining()

        return send, pause, remaining

    def _reservation(self, send):
        def reservation(op, *, saved=None, **extra):
            body = dict(operation=op, request_id=self.request["request_id"], **extra)
            reply = _checked_reservation(body, send(body) if saved is None else saved)
            if (_canonical(reply["spec"]) != _canonical(self.request["spec"])
                    or reply["duration_minutes"] != self.duration):
                raise MicroLabPoolError("The MPI reservation does not match the saved request.")
            return reply
        return reservation

    def open(self, *, timeout_s=900, poll_interval_s=5, reconcile=False):
        if type(reconcile) is not bool:
            raise ValueError("reconcile must be true or false.")
        spec, plan = self._spec()
        send, pause, remaining = self._io(timeout_s, poll_interval_s)
        ledger = _Checkpoint(self.path)
        with _exclusive(ledger):
            request = ledger.read("request.json")
            first = request is None
            if not first and self.model_version is None:
                self.model_version = request.get("model_version")
            if first:
                if (getattr(self.client, "_status_only_mpi_bridge", False)
                        or any(p.name != ".lock" for p in ledger.path.iterdir()) or reconcile):
                    raise MicroLabPoolError("Missing request in MPI reservation checkpoint.")
                self.model_version = _preflight(send, spec, plan, model_version=self.model_version, client=self.client)
                request = dict(request_id=str(uuid4()), spec=spec, duration_minutes=self.duration,
                               model_version=self.model_version, owner=_owner(self.client, check_policy=True))
                remaining()
                if not ledger.claim("request.json", request):
                    raise MicroLabPoolError("Another process opened this MPI reservation.")
            if (not _uuid(request.get("request_id")) or _canonical(request.get("spec")) != _canonical(spec)
                    or request.get("duration_minutes") != self.duration
                    or type(request.get("model_version")) is not int
                    or request["model_version"] not in (1, 2)
                    or request.get("model_version") != self.model_version
                    or request.get("owner") != _owner(self.client, check_policy=True)):
                raise MicroLabPoolError("The MPI reservation checkpoint belongs to a different configuration.")
            self.ledger, self.request = ledger, request
            reservation = self._reservation(send)
            scoped = _scoped_study(self.client)
            pending = _pending_status_only(ledger, request, solve_root=self._study_solve_root,
                                           require_root=scoped)
            cancel = self._study_cancelled if scoped else None
            if cancel is not None and not callable(cancel):
                raise MicroLabPoolError("Invalid Study cancellation callback.")
            if ledger.read("release-request.json") is not None:
                if not reconcile:
                    raise MicroLabPoolError("This reservation is releasing or released. Open with reconcile=True.")
                saved = ledger.read("placement.json")
                if not saved:
                    raise MicroLabPoolError("Missing original MPI placement.")
                self.placement = reservation("status_cpu_mpi", saved=saved)
                return self

            def reserve():
                receipt = reservation("reserve_cpu_mpi", spec=spec, duration_minutes=self.duration)
                ledger.claim("reservation.json", receipt)

            if first:
                reserve()
            try:
                self.placement = _placement(ledger, reservation, pause,
                    status_only=pending or getattr(self.client, "_status_only_mpi_bridge", False),
                    cancel=cancel)
            except ApiError as error:
                if (getattr(self.client, "_status_only_mpi_bridge", False) or not reconcile or first
                        or error.status != 404 or error.code != "microlab_mpi_reservation_not_found"
                        or any(ledger.read(n) is not None for n in ("reservation.json", "placement.json"))):
                    raise
                _preflight(send, spec, plan, model_version=self.model_version)
                if request["owner"] != _owner(self.client, check_policy=True):
                    raise MicroLabPoolError("The MicroLab account or local API changed.")
                reserve()
                self.placement = _placement(ledger, reservation, pause, cancel=cancel)
            except _PlacementCancelled as cancelled:
                self.placement = cancelled.placement
            if self.placement["reservations"][0]["status"] == "RUNNING":
                from .microlab_client_context import notify
                notify(self.client, self.placement["reservations"][0], "attached")
            if cancel is not None and cancel() and not pending:
                self.cancelled = True
                self._release_locked(reservation, pause, reconcile=True, allow_pending=True)
                self.released = True
        return self

    def __enter__(self):
        return self.open()

    def _slot(self, ledger, solve_path):
        index = 0
        while True:
            active = ledger.read(f"active-{index}.json")
            if active is None:
                return index
            if ledger.read(f"done-{index}.json") is None:
                if active != {"checkpoint": str(solve_path)}:
                    raise MicroLabPoolError("Resume the unconfirmed solve before using this worker.")
                return index
            if active == {"checkpoint": str(solve_path)}:
                return index
            index += 1

    def compute(self, problem, *, engine, steps, result, checkpoint, timeout_s=900,
                poll_interval_s=5, reconcile=False):
        if (type(reconcile) is not bool or self.ledger is None or self.placement is None
                or self.cancelled or self.released):
            raise MicroLabPoolError("Open the MPI reservation before computing.")
        intent, _ = _intent(self.client, problem, engine, steps, result, mode=self.mode, explicit_session=True)
        if intent["model"].get("schema") == "fullmag.cpu_mpi.model.v2" and self.model_version != 2:
            raise MicroLabPoolError("This reservation was opened for model v1.")
        if _canonical(intent["spec"]) != _canonical(self.request["spec"]):
            raise MicroLabPoolError("The requested solve does not match the reserved allocation.")
        send, pause, remaining = self._io(timeout_s, poll_interval_s)
        solve_path = Path(checkpoint).absolute()
        if solve_path == self.ledger.path.absolute():
            raise ValueError("Use a separate checkpoint for each solve.")
        solve_ledger = _Checkpoint(solve_path)
        with _exclusive(self.ledger):
            if self.ledger.read("release-request.json") is not None:
                raise MicroLabPoolError("This MPI reservation is releasing or released.")
            if self.request["owner"] != _owner(self.client, check_policy=True):
                raise MicroLabPoolError("The MicroLab account or local API changed.")
            # Validate the local request and submission before claiming a
            # reusable worker slot. A bad checkpoint must leave the slot free.
            expected = dict(model=intent["model"], request_id=self.request["request_id"],
                            owner=self.request["owner"])
            record = _solve_record(solve_ledger, expected)
            task = self.placement["reservations"][0]
            submitted = solve_ledger.read("submission.json")
            if getattr(self.client, "_status_only_mpi_bridge", False) and submitted is None:
                raise MicroLabPoolError("Missing original MPI submission for recovery.")
            if submitted is not None:
                if record is None:
                    raise MicroLabPoolError("Missing original MPI solve request.")
                identity, nodes, ranks = _layout(self.request["request_id"], task, record["solve_id"], self.placement)
                if _canonical(submitted) != _canonical(identity):
                    raise MicroLabPoolError("Cannot verify the original MPI submission.")
            reservation = self._reservation(send)
            placement = reservation("status_cpu_mpi")
            if submitted is None:
                _confirm_placement(task, placement["reservations"][0])
            else:
                _confirm_status_placement(task, placement["reservations"][0])
            if record is None:
                record = dict(expected, solve_id=str(uuid4()))
                if not solve_ledger.claim("solve-request.json", record):
                    raise MicroLabPoolError("Another process claimed this solve.")
            identity, nodes, ranks = _layout(self.request["request_id"], task, record["solve_id"], self.placement)
            slot = self._slot(self.ledger, solve_path)

            def claim_slot():
                # Keep the allocation releasable until staging and authorization
                # finish. Once Solve might be sent, retain this exact checkpoint.
                name = f"active-{slot}.json"
                active = {"checkpoint": str(solve_path)}
                if not self.ledger.claim(name, active) and self.ledger.read(name) != active:
                    raise MicroLabPoolError("Another process claimed the MPI worker.")

            if submitted is not None:
                claim_slot()

            def authorize(*, replay=False):
                remaining()
                if self.request["owner"] != _owner(self.client, check_policy=True):
                    raise MicroLabPoolError("The MicroLab account or local API changed.")
                if replay:
                    _confirm_placement(task, reservation("status_cpu_mpi")["reservations"][0])

            from .microlab_client_context import notify

            def solve_send(body):
                if body["operation"] == "solve_cpu_mpi":
                    notify(self.client, task, "run_requested", body["solve_id"])
                return send(body)

            answer = _solve(solve_ledger, solve_send, pause, identity, nodes, ranks, intent["model"],
                            authorize, reconcile, claim_slot=claim_slot,
                            status_only=getattr(self.client, "_status_only_mpi_bridge", False))
            self.ledger.claim(f"done-{slot}.json", {"solve_id": record["solve_id"]})
        # A failed download must never hold the worker slot or prevent release.
        return _with_outputs(self.client, result, solve_path, intent["model"], answer)

    def _release_locked(self, reservation, pause, *, reconcile, allow_pending=False):
        for path in self.ledger.path.glob("active-*.json"):
            index = path.stem.removeprefix("active-")
            if not index.isdigit() or str(int(index)) != index:
                raise MicroLabPoolError("Invalid MPI worker slot.")
            done = self.ledger.read(f"done-{index}.json")
            if done is not None:
                if set(done) != {"solve_id"} or not _uuid(done["solve_id"]):
                    raise MicroLabPoolError("Invalid completed MPI worker slot.")
                continue
            if (not _scoped_study(self.client) or self._study_cancelled is None
                    or not self._study_cancelled()):
                raise MicroLabPoolError("Resume the unconfirmed solve before releasing this reservation.")
            _unsubmitted_study_slot(self.ledger, self.request, index, self._study_solve_root)
        task = self.placement["reservations"][0]
        pending = allow_pending and task["status"] in _WAITING | _TERMINAL
        _release(self.ledger, reservation, pause, task, reconcile, allow_pending=pending)
        from .microlab_client_context import notify
        notify(self.client, task, "detached")

    def release(self, *, timeout_s=900, poll_interval_s=5, reconcile=False):
        if type(reconcile) is not bool or self.ledger is None or self.placement is None:
            raise MicroLabPoolError("Open the MPI reservation before releasing.")
        send, pause, _ = self._io(timeout_s, poll_interval_s)
        with _exclusive(self.ledger):
            if self.request["owner"] != _owner(self.client, check_policy=False):
                raise MicroLabPoolError("The MicroLab account or local API changed.")
            allow_pending = (_scoped_study(self.client) and self._study_cancelled is not None
                             and self._study_cancelled())
            self._release_locked(self._reservation(send), pause, reconcile=reconcile, allow_pending=allow_pending)
            self.released = True

    def __exit__(self, exc_type, exc, tb):
        try:
            self.release()
        except Exception as error:
            if exc_type is None:
                raise
            warnings.warn(f"MPI reservation retained for recovery: {error}", RuntimeWarning, stacklevel=2)
        return False
