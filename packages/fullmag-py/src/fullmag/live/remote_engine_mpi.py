"""On-demand Remote Engine execution over the authenticated MicroLab queue."""
from __future__ import annotations

from contextlib import closing
import json
import math
import os
from pathlib import Path
import tempfile
import time
from typing import Any
from uuid import uuid4

from fullmag.client._transport import HttpTransport

from .microlab_cpu_mpi import _canonical, _checked_reservation, _plan
from .microlab_mpi_solve import _fits_partition, _layout, _lower, _reply, _uuid
from .microlab_pool import MicroLabPool, MicroLabPoolError


class _Checkpoint:
    """Immutable records. Only the process winning a claim may submit a mutation."""

    def __init__(self, path: Path):
        self.path = path
        path.mkdir(mode=0o700, exist_ok=True)
        if path.is_symlink() or (os.name == "posix" and
                (path.stat().st_uid != os.getuid() or path.stat().st_mode & 0o077)):
            raise ValueError("Use a private checkpoint directory owned by this user.")

    def read(self, name):
        path = self.path / name
        if path.is_symlink():
            raise MicroLabPoolError("Unsafe MPI checkpoint.")
        if not path.exists():
            return None
        if not path.is_file() or path.stat().st_size > 65536:
            raise MicroLabPoolError("Invalid MPI checkpoint.")
        data = json.loads(path.read_bytes())
        if not isinstance(data, dict):
            raise MicroLabPoolError("Invalid MPI checkpoint record.")
        return data

    def claim(self, name, data):
        with tempfile.NamedTemporaryFile(dir=self.path, delete=False) as f:
            temp = Path(f.name)
            try:
                f.write(_canonical(data))
                f.flush()
                os.fsync(f.fileno())
            except BaseException:
                f.close()
                temp.unlink()
                raise
        try:
            os.link(temp, self.path / name)
            if os.name == "posix":
                fd = os.open(self.path, os.O_RDONLY | os.O_DIRECTORY)
                try:
                    os.fsync(fd)
                finally:
                    os.close(fd)
            return True
        except FileExistsError:
            return False
        finally:
            temp.unlink()


def _intent(client, problem, engine, steps, result):
    if result != "summary":
        raise ValueError("CPU MPI v1 requires an explicit summary result.")
    allocation = client.cpu_mpi_allocation()
    policy = client._synced_policy
    if not allocation or not policy:
        raise MicroLabPoolError("Configure CPU MPI and sync_policy before Compute.")
    defaults = policy["pcss_defaults"]
    if (client.routing.resolve("run") != "pcss_per_compute" or client.routing.stage_overrides
            or policy.get("stage_kind_routes", {}).get("run", policy.get("default_target")) != "pcss_per_compute"
            or policy.get("stage_overrides") or client.output_directory or client._active_reservation):
        raise MicroLabPoolError("Select on-demand Run without overrides or a file output directory.")
    expected = dict(project_id=client.project_id, partition=client.partition, cpu_mpi=client.cpu_mpi,
                    requested_device="cpu", num_cpus=client.num_cpus, memory_gb=client.memory_gb,
                    per_compute_time_limit=client.per_compute_time_limit)
    if any(_canonical(defaults.get(k)) != _canonical(v) for k, v in expected.items()):
        raise MicroLabPoolError("Remote Engine configuration changed. Call sync_policy again.")
    hours, minutes, seconds = map(int, client.per_compute_time_limit.split(":"))
    if seconds:
        raise ValueError("MicroLab MPI requires a whole-minute time limit.")
    spec = dict(mode="pcss_per_compute", project_id=client.project_id, partition=client.partition,
                num_gpus=0, allocation=allocation, max_workers=1)
    plan = _plan(spec)
    model = _lower(problem, engine, steps)
    if not _fits_partition(model, plan["budget"]["ranks"]):
        raise ValueError("The grid cannot be partitioned across the configured MPI ranks.")
    return dict(model=model, spec=spec, duration_minutes=hours * 60 + minutes), plan


def _preflight(send, spec, plan):
    catalog = send({"operation": "catalog"})
    limit = catalog.get("cpu_mpi_max_nodes")
    if (catalog.get("operation") != "catalog" or catalog.get("enabled") is not True
            or spec["partition"] not in (catalog.get("partitions") or [])
            or not any(type(p.get("id")) is int and p["id"] == spec["project_id"]
                       for p in catalog.get("projects") or [])):
        raise MicroLabPoolError("MicroLab did not confirm the project and partition.")
    if catalog.get("cpu_mpi_box_solve_enabled") is not True:
        raise MicroLabPoolError("MicroLab has not enabled the CPU MPI Box Solve gateway. No nodes reserved.")
    if type(limit) is not int or limit < spec["allocation"]["nodes"]:
        raise MicroLabPoolError("The requested CPU MPI allocation exceeds the MicroLab node limit.")
    if _canonical(send(dict(operation="plan_cpu_mpi", **spec))) != _canonical(plan):
        raise MicroLabPoolError("MicroLab returned an incompatible CPU MPI plan.")


def compute(client, problem, engine, steps, result, folder, timeout_s, interval) -> dict[str, Any]:
    if any(type(n) not in (int, float) or not math.isfinite(n) or n <= 0 for n in (timeout_s, interval)):
        raise ValueError("Provide positive finite polling and timeout intervals.")
    deadline = time.monotonic() + timeout_s
    transport = client._require_transport()
    handle = client._resolved_handle
    if not handle:
        raise MicroLabPoolError("An active MicroLab session is required.")

    def send(body):
        if body["operation"] in ("reserve_cpu_mpi", "solve_cpu_mpi", "release_cpu_mpi"):
            # A lost response can follow a successful mutation. A fresh connection
            # avoids keep-alive replay, and a zero retry budget prevents proxy retries.
            with closing(HttpTransport(transport.base_url, timeout=transport.timeout,
                                       token=transport.token, retry_budget_s=0)) as once:
                return MicroLabPool._send_queue_with_transport(once, handle, body, max_attempts=1)
        return MicroLabPool._send_queue_with_transport(transport, handle, body, max_attempts=1)

    def remaining():
        seconds = deadline - time.monotonic()
        if seconds <= 0:
            raise TimeoutError("Resume Remote Engine Compute with the same checkpoint.")
        return seconds

    def pause():
        time.sleep(min(interval, remaining()))
        remaining()

    intent, plan = _intent(client, problem, engine, steps, result)
    spec = intent["spec"]
    ledger = _Checkpoint(folder)
    request = ledger.read("request.json")
    first = False
    if request is None:
        if any(ledger.path.iterdir()):
            raise MicroLabPoolError("Missing request in a nonempty MPI checkpoint.")
        _preflight(send, spec, plan)
        remaining()
        request = dict(intent=intent, request_id=str(uuid4()), solve_id=str(uuid4()))
        first = ledger.claim("request.json", request)
        if not first:
            request = ledger.read("request.json")
    if (not request or _canonical(request.get("intent")) != _canonical(intent)
            or not _uuid(request.get("request_id")) or not _uuid(request.get("solve_id"))):
        raise MicroLabPoolError("This checkpoint belongs to a different or invalid MPI request.")
    rid = request["request_id"]

    def reservation(op, *, saved=None, **extra):
        body = dict(operation=op, request_id=rid, **extra)
        receipt = _checked_reservation(body, send(body) if saved is None else saved)
        if (_canonical(receipt["spec"]) != _canonical(spec)
                or receipt["duration_minutes"] != intent["duration_minutes"]):
            raise MicroLabPoolError("The reservation differs from the requested MPI allocation.")
        return receipt

    if first:
        lease = reservation("reserve_cpu_mpi", spec=spec, duration_minutes=intent["duration_minutes"])
        ledger.claim("reservation.json", lease)
    placement = _placement(ledger, reservation, pause)
    remaining()
    task = placement["reservations"][0]
    identity, nodes, ranks = _layout(rid, task, request["solve_id"], placement)
    answer = _solve(ledger, send, pause, identity, nodes, ranks, intent["model"])
    _release(ledger, reservation, pause, task)
    return answer


def _same_worker(old, task):
    if (old["task_id"] != task["task_id"] or old["attempt_id"] != task["attempt_id"]
            or old["slurm_job_id"] not in (None, task["slurm_job_id"])):
        raise MicroLabPoolError("Reservation attempt changed. Check MicroLab before continuing.")


def _placement(ledger, reservation, pause):
    def check_job(task):
        if task["slurm_job_id"] is not None:
            ledger.claim("job.json", {"slurm_job_id": task["slurm_job_id"]})
        job = ledger.read("job.json")
        if job is not None and job != {"slurm_job_id": task["slurm_job_id"]}:
            raise MicroLabPoolError("Slurm job changed. Check MicroLab before continuing.")

    saved = ledger.read("reservation.json")
    if saved is not None:
        op = saved.get("operation")
        if op not in ("reserve_cpu_mpi", "status_cpu_mpi"):
            raise MicroLabPoolError("Invalid MPI reservation record.")
        reservation(op, saved=saved)
    current = None
    placement = ledger.read("placement.json")
    if placement is None:
        if ledger.read("submission.json") is not None:
            raise MicroLabPoolError("Missing the original MPI placement.")
        while True:
            current = reservation("status_cpu_mpi")
            task = current["reservations"][0]
            if saved is None:
                ledger.claim("reservation.json", current)
                saved = ledger.read("reservation.json")
            _same_worker(saved["reservations"][0], task)
            check_job(task)
            if task["status"] == "RUNNING" and task["allocated_hosts"]:
                break
            if task["status"] not in ("PENDING", "QUEUED", "SUBMITTED", "RUNNING", "placement_unconfirmed"):
                raise MicroLabPoolError(f"Check MicroLab reservation {current['request_id']}: {task['status']}")
            pause()
        ledger.claim("placement.json", current)
        placement = ledger.read("placement.json")
    if not saved or not placement:
        raise MicroLabPoolError("Incomplete MPI reservation record.")
    reservation("status_cpu_mpi", saved=placement)
    original = placement["reservations"][0]
    _same_worker(saved["reservations"][0], original)
    check_job(original)
    if ledger.read("submission.json") is None:
        # A crash after recording placement may have outlived the allocation.
        # Once submitted, reads must still work on the original placement after release.
        if current is None:
            current = reservation("status_cpu_mpi")
        live = current["reservations"][0]
        _same_worker(original, live)
        if (live["status"] != "RUNNING" or not live["allocated_hosts"]
                or live["control_host"] != original["control_host"]
                or set(live["allocated_hosts"]) != set(original["allocated_hosts"])):
            raise MicroLabPoolError("Cannot confirm the original MPI placement before Solve.")
    return placement


def _solve(ledger, send, pause, identity, nodes, ranks, model):
    saved = ledger.read("result.json")
    releasing = ledger.read("release-request.json") is not None
    if saved is None and (releasing or ledger.read("released.json") is not None):
        raise MicroLabPoolError("Missing terminal MPI result.")
    submit = saved is None and ledger.claim("submission.json", identity)
    if _canonical(ledger.read("submission.json")) != _canonical(identity):
        raise MicroLabPoolError("Cannot verify the original MPI submission.")
    if saved is not None:
        op = saved.get("operation")
        if op not in ("solve_cpu_mpi", "status_cpu_mpi_solve") or saved.get("state") == "running":
            raise MicroLabPoolError("Unexpected MPI result operation or state.")
        _reply(saved, dict(operation=op, model=model, **identity), nodes, ranks)
        if releasing:
            return saved  # The only remaining operation is a read of reservation status.
    while True:
        op = "solve_cpu_mpi" if submit else "status_cpu_mpi_solve"
        body = dict(operation=op, **identity)
        if submit:
            body["model"] = model
        # The status request omits the model. Still check solver, steps and end time.
        answer = _reply(send(body), dict(body, model=model), nodes, ranks)
        if answer["state"] != "running":
            break
        submit = False
        pause()
    if not ledger.claim("result.json", answer):
        # A local result alone must never authorize releasing an allocation.
        existing = ledger.read("result.json")
        if (not existing or existing.get("operation") not in ("solve_cpu_mpi", "status_cpu_mpi_solve")
                or _canonical(dict(existing, operation=op)) != _canonical(answer)):
            raise MicroLabPoolError("Stored result differs from the MicroLab Solve receipt.")
        return existing
    return answer


def _release(ledger, reservation, pause, task):
    release = dict(task_id=task["task_id"], expected_attempt_id=task["attempt_id"],
                   expected_slurm_job_id=task["slurm_job_id"])
    done = ledger.read("released.json")
    if done is not None:
        if done.get("operation") not in ("release_cpu_mpi", "status_cpu_mpi"):
            raise MicroLabPoolError("Invalid MPI release receipt.")
        current = reservation(done["operation"], saved=done, **release)
    elif ledger.claim("release-request.json", release):
        current = reservation("release_cpu_mpi", **release)
    else:
        current = reservation("status_cpu_mpi")
    if _canonical(ledger.read("release-request.json")) != _canonical(release):
        raise MicroLabPoolError("The MPI release refers to a different attempt.")
    while True:
        latest = current["reservations"][0]
        _same_worker(task, latest)
        if latest["status"] in ("CANCELLED", "TIMEOUT", "COMPLETED"):
            ledger.claim("released.json", current)
            return
        if done is not None or latest["status"] in ("ERROR", "submission_unknown", "cancellation_unconfirmed"):
            raise MicroLabPoolError("Check release of this MPI allocation in MicroLab.")
        pause()
        current = reservation("status_cpu_mpi")
