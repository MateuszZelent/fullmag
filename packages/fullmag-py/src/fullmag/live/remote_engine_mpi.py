"""On-demand Remote Engine execution over the authenticated MicroLab queue."""
from __future__ import annotations

from contextlib import closing
import hashlib
import json
import math
import os
from pathlib import Path
import tempfile
import time
from typing import Any
from uuid import uuid4

from fullmag.client._transport import HttpTransport
from fullmag.client.errors import ApiError

from .microlab_cpu_mpi import _MODES, _canonical, _checked_reservation, _plan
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


def _intent(client, problem, engine, steps, result, *, mode="pcss_per_compute", explicit_session=False):
    if result not in ("summary", "fields"):
        raise ValueError("Select CPU MPI result='summary' or result='fields'.")
    allocation = client.cpu_mpi_allocation()
    policy = client._synced_policy
    if not allocation or not policy:
        raise MicroLabPoolError("Configure CPU MPI and sync_policy before Compute.")
    defaults = policy["pcss_defaults"]
    scope = getattr(client, "_scoped_mpi_bridge", False)
    if ((client.workspace_project_id or policy.get("stage_override_session_id"))
            and not (scope and client.workspace_project_id == policy.get("stage_override_session_id"))):
        raise MicroLabPoolError("Use run_current_study for a workspace session.")
    if (mode not in _MODES or (not explicit_session and mode != "pcss_per_compute")
            or client.routing.stage_overrides or policy.get("stage_overrides")
            or (not explicit_session and (
                client.routing.resolve("run") != mode
                or policy.get("stage_kind_routes", {}).get("run", policy.get("default_target")) != mode))
            or client.output_directory or client._active_reservation):
        raise MicroLabPoolError("Select an on-demand or explicitly reserved MPI route without overrides or a file output directory.")
    expected = dict(project_id=client.project_id, partition=client.partition, cpu_mpi=client.cpu_mpi,
                    requested_device="cpu", num_cpus=client.num_cpus, memory_gb=client.memory_gb,
                    per_compute_time_limit=client.per_compute_time_limit)
    if any(_canonical(defaults.get(k)) != _canonical(v) for k, v in expected.items()):
        raise MicroLabPoolError("Remote Engine configuration changed. Call sync_policy again.")
    hours, minutes, seconds = map(int, client.per_compute_time_limit.split(":"))
    if seconds:
        raise ValueError("MicroLab MPI requires a whole-minute time limit.")
    spec = dict(mode=mode, project_id=client.project_id, partition=client.partition,
                num_gpus=0, allocation=allocation, max_workers=1)
    plan = _plan(spec)
    prepared = getattr(client, "_prepared_spatial_mpi", None)
    if prepared is not None:
        source, prepared_engine, prepared_steps, model = prepared
        if source is not problem or prepared_engine != engine or prepared_steps != steps:
            raise ValueError("The prepared spatial model belongs to another study.")
    else:
        model = _lower(problem, engine, steps)
    if not _fits_partition(model, plan["budget"]["ranks"]):
        raise ValueError("The grid cannot be partitioned across the configured MPI ranks.")
    return dict(model=model, spec=spec, duration_minutes=hours * 60 + minutes), plan


def _preflight(send, spec, plan, *, model_version=1, client=None):
    catalog = send({"operation": "catalog"})
    if client is not None:
        client._client_context_supported = type(catalog.get("client_context_protocol")) is int and catalog["client_context_protocol"] == 1
    limit = catalog.get("cpu_mpi_max_nodes")
    if (catalog.get("operation") != "catalog" or catalog.get("enabled") is not True
            or spec["partition"] not in (catalog.get("partitions") or [])
            or (spec["project_id"] is not None and not any(
                type(p.get("id")) is int and p["id"] == spec["project_id"]
                for p in catalog.get("projects") or []))):
        raise MicroLabPoolError("MicroLab did not confirm the project and partition.")
    if model_version is None:
        model_version = 2 if catalog.get("cpu_mpi_model_v2_enabled") is True else 1
    if model_version == 2 and catalog.get("cpu_mpi_model_v2_enabled") is not True:
        raise MicroLabPoolError("MicroLab has not enabled CPU MPI model v2. No nodes reserved.")
    if catalog.get("cpu_mpi_box_solve_enabled") is not True:
        raise MicroLabPoolError("MicroLab has not enabled the CPU MPI Solve gateway. No nodes reserved.")
    if type(limit) is not int or limit < spec["allocation"]["nodes"]:
        raise MicroLabPoolError("The requested CPU MPI allocation exceeds the MicroLab node limit.")
    if _canonical(send(dict(operation="plan_cpu_mpi", **spec))) != _canonical(plan):
        raise MicroLabPoolError("MicroLab returned an incompatible CPU MPI plan.")
    return model_version


def _state_policy(client, state):
    if getattr(client, "_scoped_mpi_bridge", False):
        policies = state.get("session_policies") or {}
        return policies.get(client.workspace_project_id)
    return state.get("policy")


def _owner(client, *, check_policy):
    state = client.state()
    auth = state.get("auth_preflight") or {}
    user = auth.get("username")
    if auth.get("signed_in") is not True or not isinstance(user, str) or not user:
        raise MicroLabPoolError("Sign in to MicroLab before computing.")
    if check_policy and _canonical(_state_policy(client, state)) != _canonical(client._synced_policy):
        raise MicroLabPoolError("Remote Engine policy changed. Review the current settings.")
    return hashlib.sha256(_canonical([client._require_transport().base_url, user])).hexdigest()


def compute(client, problem, engine, steps, result, folder, timeout_s, interval, reconcile) -> dict[str, Any]:
    if type(reconcile) is not bool:
        raise ValueError("reconcile must be true or false.")
    if any(type(n) not in (int, float) or not math.isfinite(n) or n <= 0 for n in (timeout_s, interval)):
        raise ValueError("Provide positive finite polling and timeout intervals.")
    deadline = time.monotonic() + timeout_s
    transport = client._require_transport()
    handle = client._resolved_handle
    if not handle:
        raise MicroLabPoolError("An active MicroLab session is required.")

    def send(body):
        remaining()
        if body["operation"] in ("reserve_cpu_mpi", "stage_cpu_mpi_model", "solve_cpu_mpi", "release_cpu_mpi"):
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
        if getattr(client, "_status_only_mpi_bridge", False):
            raise MicroLabPoolError("Missing original MPI request for recovery.")
        if any(ledger.path.iterdir()):
            raise MicroLabPoolError("Missing request in a nonempty MPI checkpoint.")
        if reconcile:
            raise MicroLabPoolError("Reconciliation requires an existing checkpoint.")
        _preflight(send, spec, plan, model_version=2 if intent["model"].get("schema") == "fullmag.cpu_mpi.model.v2" else 1, client=client)
        request = dict(intent=intent, request_id=str(uuid4()), solve_id=str(uuid4()),
                       owner=_owner(client, check_policy=True))
        remaining()
        first = ledger.claim("request.json", request)
        if not first:
            request = ledger.read("request.json")
    if (not request or _canonical(request.get("intent")) != _canonical(intent)
            or not _uuid(request.get("request_id")) or not _uuid(request.get("solve_id"))):
        raise MicroLabPoolError("This checkpoint belongs to a different or invalid MPI request.")
    rid = request["request_id"]

    def authorize():
        if request.get("owner") != _owner(client, check_policy=True):
            raise MicroLabPoolError("The MicroLab account or local API changed.")
        remaining()

    if not first and request.get("owner") != _owner(client, check_policy=False):
        raise MicroLabPoolError("The MicroLab account or local API changed.")

    def reservation(op, *, saved=None, **extra):
        body = dict(operation=op, request_id=rid, **extra)
        receipt = _checked_reservation(body, send(body) if saved is None else saved)
        if (_canonical(receipt["spec"]) != _canonical(spec)
                or receipt["duration_minutes"] != intent["duration_minutes"]):
            raise MicroLabPoolError("The reservation differs from the requested MPI allocation.")
        return receipt

    def reserve():
        lease = reservation("reserve_cpu_mpi", spec=spec, duration_minutes=intent["duration_minutes"])
        ledger.claim("reservation.json", lease)

    if first:
        reserve()
    try:
        placement = _placement(ledger, reservation, pause)
    except ApiError as error:
        if (getattr(client, "_status_only_mpi_bridge", False) or not reconcile or first
                or error.status != 404 or error.code != "microlab_mpi_reservation_not_found"
                or any(ledger.read(name) is not None for name in ("reservation.json", "job.json", "placement.json",
                                                                 "submission.json", "result.json"))):
            raise
        _preflight(send, spec, plan, model_version=2 if intent["model"].get("schema") == "fullmag.cpu_mpi.model.v2" else 1)
        authorize()
        reserve()
        placement = _placement(ledger, reservation, pause)
    remaining()
    task = placement["reservations"][0]
    from .microlab_client_context import notify
    if task["status"] == "RUNNING":
        notify(client, task, "attached")
    identity, nodes, ranks = _layout(rid, task, request["solve_id"], placement)

    def authorize_solve(*, replay=False):
        if replay:
            current = reservation("status_cpu_mpi")
            _confirm_placement(task, current["reservations"][0])
        authorize()

    def solve_send(body):
        if body["operation"] == "solve_cpu_mpi":
            notify(client, task, "run_requested", body["solve_id"])
        return send(body)

    answer = _solve(ledger, solve_send, pause, identity, nodes, ranks, intent["model"], authorize_solve, reconcile,
                    status_only=getattr(client, "_status_only_mpi_bridge", False))
    _release(ledger, reservation, pause, task, reconcile)
    notify(client, task, "detached")
    return _with_outputs(client, result, folder, intent["model"], answer)


def _with_outputs(client, result, folder, model, answer):
    if result != "fields" or answer["state"] != "succeeded":
        return answer
    from .remote_engine_mpi_outputs import fetch

    # Reuse the exact input mesh. Keep large arrays out of the replay ledger.
    outputs = fetch(client, None, folder, prepared=model, expected=answer)
    return dict(answer, outputs=outputs)


def _same_worker(old, task):
    if (old["task_id"] != task["task_id"] or old["attempt_id"] != task["attempt_id"]
            or old["slurm_job_id"] not in (None, task["slurm_job_id"])):
        raise MicroLabPoolError("Reservation attempt changed. Check MicroLab before continuing.")


_WAITING = frozenset({"PENDING", "QUEUED", "DISPATCHING", "SUBMITTED", "CONFIGURING"})
_TERMINAL = frozenset({"CANCELLED", "TIMEOUT", "COMPLETED"})


class _PlacementCancelled(Exception):
    def __init__(self, placement):
        self.placement = placement


def _placement(ledger, reservation, pause, *, status_only=False, cancel=None):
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
            if (cancel is not None and cancel() and task["status"] not in _WAITING | _TERMINAL
                    and not (task["status"] == "RUNNING" and task["allocated_hosts"])):
                raise MicroLabPoolError("Cannot safely cancel an unconfirmed MPI placement.")
            if cancel is not None and cancel() and task["status"] in _WAITING | _TERMINAL:
                # The authenticated receipt pins the exact attempt and job even
                # when the scheduler has not assigned hosts yet.
                if any(ledger.path.glob("active-*.json")):
                    raise MicroLabPoolError("An unconfirmed solve prevents cancelling this placement.")
                ledger.claim("placement.json", current)
                raise _PlacementCancelled(ledger.read("placement.json"))
            if task["status"] == "RUNNING" and task["allocated_hosts"]:
                break
            if task["status"] not in ("PENDING", "QUEUED", "DISPATCHING", "SUBMITTED", "CONFIGURING",
                                      "RUNNING", "placement_unconfirmed"):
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
        if original["status"] in _WAITING:
            if cancel is None or not cancel():
                raise MicroLabPoolError("The queued MPI placement is only valid for cancellation.")
            _confirm_cancel_placement(original, current["reservations"][0])
        elif status_only:
            _confirm_status_placement(original, current["reservations"][0])
        else:
            _confirm_placement(original, current["reservations"][0])
    return placement


def _confirm_placement(original, live):
    _same_worker(original, live)
    if (live["status"] != "RUNNING" or not live["allocated_hosts"]
            or live["control_host"] != original["control_host"]
            or set(live["allocated_hosts"]) != set(original["allocated_hosts"])):
        raise MicroLabPoolError("Cannot confirm the original MPI placement before Solve.")


def _confirm_status_placement(original, live):
    """Allow only an identity-preserving status read after allocation expiry."""
    _same_worker(original, live)
    if live["status"] == "RUNNING":
        _confirm_placement(original, live)
    elif (live["status"] not in ("CANCELLED", "TIMEOUT", "COMPLETED")
          or (live["allocated_hosts"] and
              (set(live["allocated_hosts"]) != set(original["allocated_hosts"])
               or live["control_host"] != original["control_host"]))
          or (not live["allocated_hosts"] and live["control_host"] is not None)):
        raise MicroLabPoolError("Cannot verify the original MPI attempt for status.")


def _solve(ledger, send, pause, identity, nodes, ranks, model, authorize, reconcile, *,
           claim_slot=None, status_only=False):
    if status_only and ledger.read("submission.json") is None:
        raise MicroLabPoolError("Missing original MPI submission for recovery.")
    saved = ledger.read("result.json")
    releasing = ledger.read("release-request.json") is not None
    if saved is None and (releasing or ledger.read("released.json") is not None):
        raise MicroLabPoolError("Missing terminal MPI result.")
    submit = False
    if saved is None and ledger.read("submission.json") is None:
        authorize()
        # A partial upload is safe to repeat from offset zero for this exact
        # identity and payload. Record a possible Solve only after staging.
        if model.get("schema") == "fullmag.cpu_mpi.model.v2":
            from .microlab_mpi_solve import _stage_model

            _stage_model(send, identity, model)
            authorize(replay=True)
        if claim_slot is not None:
            claim_slot()
        submit = ledger.claim("submission.json", identity)
    if _canonical(ledger.read("submission.json")) != _canonical(identity):
        raise MicroLabPoolError("Cannot verify the original MPI submission.")
    if saved is not None:
        op = saved.get("operation")
        if op not in ("solve_cpu_mpi", "status_cpu_mpi_solve") or saved.get("state") == "running":
            raise MicroLabPoolError("Unexpected MPI result operation or state.")
        _reply(saved, dict(operation=op, model=model, **identity), nodes, ranks)
        if releasing and (not reconcile or ledger.read("released.json") is not None):
            return saved  # The only remaining operation is a read of reservation status.
    while True:
        op = "solve_cpu_mpi" if submit else "status_cpu_mpi_solve"
        body = dict(operation=op, **identity)
        if submit:
            body["model"] = model
        # The status request omits the model. Still check solver, steps and end time.
        try:
            received = send(body)
        except ApiError as error:
            if (status_only or not reconcile or submit or saved is not None or error.status != 502
                    or error.code != "microlab_queue_error"):
                raise
            # Only explicit reconciliation may replay an identical, fenced Solve.
            authorize(replay=True)
            if model.get("schema") == "fullmag.cpu_mpi.model.v2":
                from .microlab_mpi_solve import _stage_model

                _stage_model(send, identity, model)
                authorize(replay=True)
            submit, reconcile = True, False
            continue
        reconcile = False
        answer = _reply(received, dict(body, model=model), nodes, ranks)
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


def _confirm_cancel_placement(original, live):
    """Check a queued attempt before cancelling it by its exact identity."""
    if original["slurm_job_id"] != live["slurm_job_id"]:
        raise MicroLabPoolError("The queued MPI job changed before cancellation.")
    _same_worker(original, live)
    if live["status"] in _WAITING | _TERMINAL | {"cancellation_requested"}:
        if live["allocated_hosts"] or live["control_host"] is not None:
            raise MicroLabPoolError("Unexpected placement for the queued MPI attempt.")
    elif live["status"] == "RUNNING":
        _confirm_placement(live, live)
    else:
        raise MicroLabPoolError("Cannot verify the queued MPI attempt for cancellation.")


def _release(ledger, reservation, pause, task, reconcile, *, allow_pending=False):
    release = dict(task_id=task["task_id"], expected_attempt_id=task["attempt_id"],
                   expected_slurm_job_id=task["slurm_job_id"])
    done = ledger.read("released.json")
    if done is not None:
        if done.get("operation") not in ("release_cpu_mpi", "status_cpu_mpi"):
            raise MicroLabPoolError("Invalid MPI release receipt.")
        current = reservation(done["operation"], saved=done, **release)
    elif ledger.read("release-request.json") is None:
        # A Solve may have been recovered after the allocation expired.
        # Read the original attempt before deciding whether a release is needed.
        current = reservation("status_cpu_mpi")
        live = current["reservations"][0]
        confirm = _confirm_cancel_placement if allow_pending else _confirm_status_placement
        confirm(task, live)
        if ledger.claim("release-request.json", release) and live["status"] in (
                {"RUNNING"} | (_WAITING if allow_pending else frozenset())):
            current = reservation("release_cpu_mpi", **release)
    else:
        current = reservation("status_cpu_mpi")
        if (reconcile and _canonical(ledger.read("release-request.json")) == _canonical(release)
                and current["reservations"][0]["status"] in (
                    {"RUNNING"} | (_WAITING if allow_pending else frozenset()))):
            confirm = _confirm_cancel_placement if allow_pending else _confirm_status_placement
            confirm(task, current["reservations"][0])
            current = reservation("release_cpu_mpi", **release)
    if _canonical(ledger.read("release-request.json")) != _canonical(release):
        raise MicroLabPoolError("The MPI release refers to a different attempt.")
    while True:
        latest = current["reservations"][0]
        _same_worker(task, latest)
        if allow_pending:
            # A cancellation response can omit placement while the scheduler
            # is stopping the job. The pinned job identity must still match.
            if task["slurm_job_id"] != latest["slurm_job_id"]:
                raise MicroLabPoolError("The queued MPI job changed during cancellation.")
        if latest["status"] in ("CANCELLED", "TIMEOUT", "COMPLETED"):
            ledger.claim("released.json", current)
            return
        if done is not None or latest["status"] in ("ERROR", "submission_unknown", "cancellation_unconfirmed"):
            raise MicroLabPoolError("Check release of this MPI allocation in MicroLab.")
        pause()
        current = reservation("status_cpu_mpi")
