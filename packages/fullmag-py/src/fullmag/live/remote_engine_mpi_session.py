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
    _Checkpoint, _confirm_placement, _intent, _owner, _placement, _preflight, _release, _solve,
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


class MpiReservation:
    """Reserve once, run sequential solves, and explicitly release the allocation.

    Reopen the same private checkpoint after an interruption. If a solve is
    unconfirmed, resume it with its original solve checkpoint before releasing.
    """

    def __init__(self, client, mode: str, checkpoint: Path, duration, model_version: int | None):
        from .remote_engine import parse_reserved_duration_minutes

        if mode not in _MODES or mode == "pcss_per_compute":
            raise ValueError("Select a reusable MicroLab mode. Use compute() for pcss_per_compute.")
        if model_version is not None and (type(model_version) is not int or model_version not in (1, 2)):
            raise ValueError("model_version must be 1 or 2.")
        self.model_version = model_version
        self.client = client
        self.mode = mode
        self.path = checkpoint
        self.duration = parse_reserved_duration_minutes(
            client.reserved_duration_minutes if duration is None else duration)
        self.ledger = None
        self.request = None
        self.placement = None

    def _spec(self):
        c = self.client
        allocation = c.cpu_mpi_allocation()
        policy = c._synced_policy
        if not allocation or not policy or c.workspace_project_id or c.output_directory or c._active_reservation:
            raise MicroLabPoolError("Configure and sync a standalone CPU MPI engine before reserving.")
        defaults = policy.get("pcss_defaults") or {}
        expected = dict(project_id=c.project_id, partition=c.partition, cpu_mpi=c.cpu_mpi,
                        requested_device="cpu", num_cpus=c.num_cpus, memory_gb=c.memory_gb)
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
                if any(p.name != ".lock" for p in ledger.path.iterdir()) or reconcile:
                    raise MicroLabPoolError("Missing request in MPI reservation checkpoint.")
                self.model_version = _preflight(send, spec, plan, model_version=self.model_version)
                request = dict(request_id=str(uuid4()), spec=spec, duration_minutes=self.duration,
                               model_version=self.model_version, owner=_owner(self.client, check_policy=True))
                remaining()
                if not ledger.claim("request.json", request):
                    raise MicroLabPoolError("Another process opened this MPI reservation.")
            if (not _uuid(request.get("request_id")) or _canonical(request.get("spec")) != _canonical(spec)
                    or request.get("duration_minutes") != self.duration
                    or request.get("model_version") != self.model_version
                    or request.get("owner") != _owner(self.client, check_policy=True)):
                raise MicroLabPoolError("The MPI reservation checkpoint belongs to a different configuration.")
            self.ledger, self.request = ledger, request
            reservation = self._reservation(send)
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
                self.placement = _placement(ledger, reservation, pause)
            except ApiError as error:
                if (not reconcile or first or error.status != 404
                        or error.code != "microlab_mpi_reservation_not_found"
                        or any(ledger.read(n) is not None for n in ("reservation.json", "placement.json"))):
                    raise
                _preflight(send, spec, plan, model_version=self.model_version)
                if request["owner"] != _owner(self.client, check_policy=True):
                    raise MicroLabPoolError("The MicroLab account or local API changed.")
                reserve()
                self.placement = _placement(ledger, reservation, pause)
        return self

    def __enter__(self):
        return self.open()

    def _slot(self, ledger, solve_path):
        index = 0
        while True:
            active = ledger.read(f"active-{index}.json")
            if active is None:
                active = {"checkpoint": str(solve_path)}
                if not ledger.claim(f"active-{index}.json", active):
                    raise MicroLabPoolError("Another process claimed the MPI worker.")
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
        if type(reconcile) is not bool or self.ledger is None or self.placement is None:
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
            reservation = self._reservation(send)
            placement = reservation("status_cpu_mpi")
            task = self.placement["reservations"][0]
            _confirm_placement(task, placement["reservations"][0])
            slot = self._slot(self.ledger, solve_path)
            record = solve_ledger.read("solve-request.json")
            expected = dict(model=intent["model"], request_id=self.request["request_id"],
                            owner=self.request["owner"])
            if record is None:
                if any(p.name != ".lock" for p in solve_ledger.path.iterdir()):
                    raise MicroLabPoolError("Missing solve request in a nonempty checkpoint.")
                record = dict(expected, solve_id=str(uuid4()))
                if not solve_ledger.claim("solve-request.json", record):
                    raise MicroLabPoolError("Another process claimed this solve.")
            if (not _uuid(record.get("solve_id"))
                    or _canonical({k: record.get(k) for k in expected}) != _canonical(expected)):
                raise MicroLabPoolError("The solve checkpoint belongs to a different request.")
            identity, nodes, ranks = _layout(self.request["request_id"], task, record["solve_id"], self.placement)

            def authorize(*, replay=False):
                remaining()
                if self.request["owner"] != _owner(self.client, check_policy=True):
                    raise MicroLabPoolError("The MicroLab account or local API changed.")
                if replay:
                    _confirm_placement(task, reservation("status_cpu_mpi")["reservations"][0])

            answer = _solve(solve_ledger, send, pause, identity, nodes, ranks, intent["model"], authorize, reconcile)
            self.ledger.claim(f"done-{slot}.json", {"solve_id": record["solve_id"]})
            return answer

    def release(self, *, timeout_s=900, poll_interval_s=5, reconcile=False):
        if type(reconcile) is not bool or self.ledger is None or self.placement is None:
            raise MicroLabPoolError("Open the MPI reservation before releasing.")
        send, pause, _ = self._io(timeout_s, poll_interval_s)
        with _exclusive(self.ledger):
            if self.request["owner"] != _owner(self.client, check_policy=False):
                raise MicroLabPoolError("The MicroLab account or local API changed.")
            for path in self.ledger.path.glob("active-*.json"):
                index = path.stem.removeprefix("active-")
                if not index.isdigit() or self.ledger.read(f"done-{index}.json") is None:
                    raise MicroLabPoolError("Resume the unconfirmed solve before releasing this reservation.")
            _release(self.ledger, self._reservation(send), pause, self.placement["reservations"][0], reconcile)

    def __exit__(self, exc_type, exc, tb):
        try:
            self.release()
        except Exception as error:
            if exc_type is None:
                raise
            warnings.warn(f"MPI reservation retained for recovery: {error}", RuntimeWarning, stacklevel=2)
        return False
