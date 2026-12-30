"""Authenticated, read-only sizing for one distributed CPU computation."""

from __future__ import annotations

import hashlib
import json
import os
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


def _canonical(value: Any) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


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
    if mode not in _MODES:
        raise ValueError("Unsupported MicroLab mode")
    if project_id is None:
        if mode != "pcss_runner":
            raise ValueError("Only a personal Shared Runner may omit project_id")
    elif type(project_id) is not int or project_id <= 0:
        raise ValueError("project_id must be a positive integer")
    if (type(max_workers) is not int or not 1 <= max_workers <= 32
            or (mode != "pool" and max_workers != 1)):
        raise ValueError("Only pool mode supports multiple workers (1 to 32)")

    ranks_per_node = layout.ranks_per_node
    nodes, remainder = divmod(layout.ranks, ranks_per_node)
    if remainder or nodes not in (2, 3) or ranks_per_node not in (1, 2):
        raise ValueError("Expected 2 or 3 equal nodes with 1 or 2 ranks each")
    solver = ranks_per_node * layout.threads_per_rank
    reserved = solver + 4
    if not 10 <= reserved <= (48 if mode == "remote" else 128):
        raise ValueError("CPU count including control cores is outside the per-node limits")
    if (type(memory_mib_per_node) is not int or memory_mib_per_node % 1024
            or not 24 * 1024 <= memory_mib_per_node <= (700 if mode == "remote" else 1024) * 1024):
        raise ValueError("memory_mib_per_node must be a whole GiB within the per-node limits")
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
    expected = {
        **identity,
        "allocation_sha256": hashlib.sha256(_canonical(allocation)).hexdigest(),
        "budget": {
            "ranks": layout.ranks, "solver_cpus": nodes * solver,
            "allocated_cpus": nodes * reserved, "allocated_cpus_per_node": reserved,
            "memory_mib": total_mib, "slurm_cpus_per_task": reserved // ranks_per_node,
            "concurrent_nodes": nodes * max_workers,
        },
        "can_submit": False,
        "reasons": ["MPI_RUNTIME_UNQUALIFIED"],
    }

    handle = (session_handle or os.environ.get(MICROLAB_SESSION_ENV) or "").strip()
    if not handle:
        raise MicroLabAuthenticationError("An existing MicroLab session handle is required")
    base = normalize_base_url(resolve_url(local_api_url))
    if not is_loopback_host(urlsplit(base).hostname):
        raise ValueError("MicroLab planning requires a local Fullmag API")
    transport = HttpTransport(base, timeout=15.0, token=local_api_token)
    try:
        reply = MicroLabPool._send_queue_with_transport(
            transport, handle, {**identity, "num_gpus": 0}, max_attempts=1,
        )
    finally:
        transport.close()
    if _canonical(reply) != _canonical(expected):
        raise MicroLabPoolError("MicroLab returned an incompatible CPU MPI plan")
    return reply
