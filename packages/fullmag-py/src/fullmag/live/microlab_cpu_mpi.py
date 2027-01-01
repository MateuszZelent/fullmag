"""Authenticated sizing and explicit CPU MPI reservations on PCSS."""

from __future__ import annotations

import hashlib
import json
import os
import re
from uuid import UUID
from typing import Any, Literal
from urllib.parse import urlsplit

from fullmag.client import resolve_url
from fullmag.client._transport import HttpTransport, is_loopback_host, normalize_base_url
from fullmag.model.compute_resources import ComputeResources
from .microlab_pool import (
    CPU_ONLY_PARTITIONS,
    MICROLAB_SESSION_ENV,
    MicroLabAuthenticationError,
    MicroLabPool,
    MicroLabPoolError,
)

_MODES = frozenset({
    "pcss_runner", "pcss_per_compute", "pcss_reserved", "headless",
    "remote-controlled", "remote", "pool",
})


def _valid_topology(nodes: int, ranks_per_node: int) -> bool:
    """The calibration and large runs use one rank per node."""
    return (type(nodes) is int and type(ranks_per_node) is int
            and 1 <= nodes <= 15
            and (ranks_per_node == 1 or (nodes in (2, 3) and ranks_per_node == 2)))


def _valid_rank_count(nodes: int, ranks: int) -> bool:
    return (type(nodes) is int and nodes > 0 and type(ranks) is int
            and ranks % nodes == 0 and _valid_topology(nodes, ranks // nodes))


def _valid_node_count(nodes: int) -> bool:
    return _valid_topology(nodes, 1)


def _canonical(value: Any) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def _plan(spec: dict[str, Any]) -> dict[str, Any]:
    a = spec["allocation"]
    n, r, t, workers = a["nodes"], a["ranks_per_node"], a["threads_per_rank"], spec["max_workers"]
    memory = a["memory_mib_per_node"]
    if (set(spec) != {"mode", "project_id", "partition", "max_workers", "num_gpus", "allocation"}
            or set(a) != {"schema", "fabric", "nodes", "ranks_per_node", "threads_per_rank", "memory_mib_per_node"}
            or a["schema"] != "fullmag.microlab.cpu_mpi.v1" or a["fabric"] != "infiniband_required"
            or spec["mode"] not in _MODES or spec["partition"] not in CPU_ONLY_PARTITIONS
            or any(type(i) is not int for i in (n, r, t, memory, workers, spec["num_gpus"]))
            or spec["num_gpus"] != 0 or not _valid_topology(n, r) or t < 1
            or not 1 <= workers <= 32 or (spec["mode"] != "pool" and workers != 1)
            or not 10 <= r*t+4 <= (48 if spec["mode"] == "remote" else 128)
            or memory % 1024 or not 24 <= memory // 1024 <= (700 if spec["mode"] == "remote" else 1024)):
        raise ValueError("Invalid MicroLab CPU MPI specification")
    project = spec["project_id"]
    if not ((project is None and spec["mode"] in ("pcss_runner", "pcss_reserved", "pcss_per_compute")) or
            (type(project) is int and project > 0)):
        raise ValueError("Invalid MicroLab project scope")
    reserved = r * t + 4
    return {
        "operation": "plan_cpu_mpi", **{k: v for k, v in spec.items() if k != "num_gpus"},
        "allocation_sha256": hashlib.sha256(_canonical(a)).hexdigest(),
        "budget": {
            "ranks": n * r, "solver_cpus": n * r * t,
            "allocated_cpus": n * reserved, "allocated_cpus_per_node": reserved,
            "memory_mib": n * memory, "slurm_cpus_per_task": reserved // r,
            "concurrent_nodes": n * workers,
        },
        "can_submit": False,
        "reasons": ["MPI_RUNTIME_UNQUALIFIED"],
    }


def _send(body, local_api_url, local_api_token, session_handle):
    handle = (session_handle or os.environ.get(MICROLAB_SESSION_ENV) or "").strip()
    if not handle:
        raise MicroLabAuthenticationError("An existing MicroLab session handle is required")
    base = normalize_base_url(resolve_url(local_api_url))
    if not is_loopback_host(urlsplit(base).hostname):
        raise ValueError("MicroLab requires a local Fullmag API")
    transport = HttpTransport(base, timeout=15.0, token=local_api_token)
    try:
        reply = MicroLabPool._send_queue_with_transport(
            transport, handle, body, max_attempts=1,
        )
    finally:
        transport.close()
    return reply


def plan_microlab_cpu_mpi(
    resources: ComputeResources,
    *,
    mode: str,
    partition: Literal["standard", "proxima-cpu"],
    memory_mib_per_node: int,
    project_id: int | None = None,
    max_workers: int = 1,
    local_api_url: str | None = None,
    local_api_token: str | None = None,
    session_handle: str | None = None,
) -> dict[str, Any]:
    """Estimate a CPU MPI allocation using an existing local MicroLab session.

    Reads the pool topology from ComputeResources. Each worker is a separate
    simulation. The result is a sizing estimate, never a reservation, solver
    capability, scheduling decision or proof of InfiniBand connectivity.
    """
    if not isinstance(resources, ComputeResources):
        raise TypeError("resources must be a ComputeResources request")
    layout = resources.parallelism
    if resources.target.kind != "pool" or layout is None:
        raise ValueError("Select an explicit pool and distributed CPU resources")
    if layout.gpus_per_rank or resources.gpu is not None or partition not in CPU_ONLY_PARTITIONS:
        raise ValueError("CPU MPI requires a CPU partition and no GPUs")
    ranks_per_node = layout.ranks_per_node
    nodes, remainder = divmod(layout.ranks, ranks_per_node)
    if remainder or not _valid_topology(nodes, ranks_per_node):
        raise ValueError("Expected 1..15 nodes with one rank each, or 2 or 3 nodes with two ranks each")
    if type(memory_mib_per_node) is not int:
        raise ValueError("memory_mib_per_node must be an integer")
    total_mib = nodes * memory_mib_per_node
    if (resources.ram.reservation_bytes or 0) > total_mib * 1024**2:
        raise ValueError("Requested RAM exceeds the entire allocation")

    allocation = {
        "schema": "fullmag.microlab.cpu_mpi.v1",
        "nodes": nodes,
        "ranks_per_node": ranks_per_node,
        "threads_per_rank": layout.threads_per_rank,
        "memory_mib_per_node": memory_mib_per_node,
        "fabric": "infiniband_required",
    }
    identity = {
        "operation": "plan_cpu_mpi", "mode": mode, "partition": partition,
        "project_id": project_id, "allocation": allocation, "max_workers": max_workers,
    }
    body = {**identity, "num_gpus": 0}
    expected = _plan({k: v for k, v in body.items() if k != "operation"})
    reply = _send(body, local_api_url, local_api_token, session_handle)
    if _canonical(reply) != _canonical(expected):
        raise MicroLabPoolError("MicroLab returned an incompatible CPU MPI plan")
    return reply


def _valid_task(task: dict, nodes: int) -> bool:
    ident, job = task["task_id"], task["slurm_job_id"]
    hosts, control = task["allocated_hosts"], task["control_host"]
    checkout = task.get("fullmag_checkout")
    valid_checkout = checkout is None or (
        isinstance(checkout, dict) and set(checkout) == {"commit", "release", "sif_sha256"}
        and all(isinstance(checkout[k], str) for k in checkout)
        and re.fullmatch(r"[a-f0-9]{40}", checkout["commit"])
        and re.fullmatch(r"[a-f0-9]{12}-[a-f0-9]{20}", checkout["release"])
        and checkout["release"].startswith(checkout["commit"][:12] + "-")
        and re.fullmatch(r"[a-f0-9]{64}", checkout["sif_sha256"])
    )
    return (
        set(task) - {"fullmag_checkout"} == {"task_id", "attempt_id", "slurm_job_id", "status", "allocated_hosts", "control_host"}
        and valid_checkout
        and type(ident) is int and ident > 0
        and all(re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", task[k]) for k in ("attempt_id", "status"))
        and (job is None or re.fullmatch(r"[1-9][0-9]{0,18}", job))
        and isinstance(hosts, list)
        and ((not hosts and control is None) or (
            job is not None and len(hosts) == nodes and control in hosts
            and all(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9.-]{0,252}", h) for h in hosts)
            and len({h.split(".")[0].lower() for h in hosts}) == nodes
        ))
    )


def _reservation(body, local_api_url, local_api_token, session_handle):
    request_id = body["request_id"]
    if not isinstance(request_id, str) or str(UUID(request_id)) != request_id or not UUID(request_id).int:
        raise ValueError("Use a nonzero canonical UUID as request_id")
    reply = _send(body, local_api_url, local_api_token, session_handle)
    return _checked_reservation(body, reply)


def _checked_reservation(body, reply):
    request_id = body["request_id"]
    try:
        tasks, spec = reply["reservations"], reply["spec"]
        jobs = [r["slurm_job_id"] for r in tasks if r["slurm_job_id"] is not None]
        valid = (
            set(reply) == {"operation", "request_id", "spec", "duration_minutes",
                           "allocation_sha256", "reservations", "can_submit"}
            and reply["operation"] == body["operation"] and reply["request_id"] == request_id
            and reply["can_submit"] is False
            and type(reply["duration_minutes"]) is int and 1 <= reply["duration_minutes"] <= 10080
            and reply["allocation_sha256"] == _plan(spec)["allocation_sha256"]
            and _canonical(spec) == _canonical(body.get("spec", spec))
            and reply["duration_minutes"] == body.get("duration_minutes", reply["duration_minutes"])
            and len(tasks) == spec["max_workers"] == len({r["task_id"] for r in tasks})
            and len(jobs) == len(set(jobs))
            and all(_valid_task(r, spec["allocation"]["nodes"]) for r in tasks)
            and ("task_id" not in body or any(
                r["task_id"] == body["task_id"] and r["attempt_id"] == body["expected_attempt_id"]
                and r["slurm_job_id"] == body["expected_slurm_job_id"] for r in tasks
            ))
        )
    except (KeyError, TypeError, ValueError):
        valid = False
    if not valid:
        raise MicroLabPoolError("MicroLab returned an incompatible CPU MPI reservation")
    return reply


def reserve_microlab_cpu_mpi(
    plan: dict[str, Any], *, request_id: str, duration_minutes: int,
    local_api_url: str | None = None, local_api_token: str | None = None,
    session_handle: str | None = None,
) -> dict[str, Any]:
    """Request one Slurm allocation per planned worker. Persist the UUID before sending.

    This reserves resources only. A timeout can be resolved with the same UUID.
    """
    if type(duration_minutes) is not int or not 1 <= duration_minutes <= 10080:
        raise ValueError("Expected 1 to 10080 minutes")
    try:
        spec = {k: plan[k] for k in ("mode", "project_id", "partition", "allocation", "max_workers")}
        spec["num_gpus"] = 0
        if _canonical(_plan(spec)) != _canonical(plan):
            raise ValueError("Changed CPU MPI plan")
    except (KeyError, TypeError, ValueError) as exc:
        raise ValueError("A valid plan_microlab_cpu_mpi result is required") from exc
    return _reservation({"operation": "reserve_cpu_mpi", "request_id": request_id,
                         "duration_minutes": duration_minutes, "spec": spec},
                        local_api_url, local_api_token, session_handle)


def microlab_cpu_mpi_status(
    request_id: str, *, local_api_url: str | None = None, local_api_token: str | None = None,
    session_handle: str | None = None,
) -> dict[str, Any]:
    """Read the owner's reservation, including all independent workers, without submitting."""
    return _reservation({"operation": "status_cpu_mpi", "request_id": request_id},
                        local_api_url, local_api_token, session_handle)


def release_microlab_cpu_mpi(
    request_id: str, *, reservation: dict[str, Any], local_api_url: str | None = None,
    local_api_token: str | None = None, session_handle: str | None = None,
) -> dict[str, Any]:
    """Release one worker using the task, attempt and Slurm identity last observed."""
    try:
        count = len(reservation["allocated_hosts"])
        if (count != 0 and not _valid_node_count(count)) or not _valid_task(reservation, count):
            raise ValueError("Invalid reservation")
    except (KeyError, TypeError, ValueError) as exc:
        raise ValueError("Expected one reservation from microlab_cpu_mpi_status") from exc
    return _reservation({"operation": "release_cpu_mpi", "request_id": request_id,
                         "task_id": reservation["task_id"], "expected_attempt_id": reservation["attempt_id"],
                         "expected_slurm_job_id": reservation["slurm_job_id"]},
                        local_api_url, local_api_token, session_handle)
