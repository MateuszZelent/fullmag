"""Local wire-contract tests for every supported MicroLab CPU MPI layout."""
import hashlib
import json
from types import SimpleNamespace

import pytest

import fullmag as fm
from fullmag.client._transport import HttpTransport
from fullmag.live.microlab_cpu_mpi import _valid_topology
from fullmag.live.microlab_mpi_solve import _reply
from fullmag.live.microlab_pool import MicroLabPoolError, SESSION_HEADER

MODES = ("pcss_runner", "pcss_per_compute", "pcss_reserved", "headless",
         "remote-controlled", "remote", "pool")
LAYOUTS = tuple((n, 1) for n in range(1, 16)) + ((2, 2), (3, 2))
REQUEST = "9ed25cb0-eda3-45a1-88c9-eab60fa246b7"
SOLVE = "190b68ad-9a58-4e8d-a47c-6eaa9b96fb74"
OPTIONS = dict(local_api_url="http://localhost:8081", session_handle="local-test")


def resources(nodes, ranks_per_node):
    return fm.ComputeResources(
        target=fm.ComputeTarget(kind="pool", id="cpu-test"),
        cpu=fm.CpuResources(threads=8),
        parallelism=fm.DistributedResources(
            ranks=nodes * ranks_per_node, ranks_per_node=ranks_per_node, threads_per_rank=8),
    )


def allocation_digest(allocation):
    encoded = json.dumps(allocation, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()
    return hashlib.sha256(encoded).hexdigest()


def plan_reply(spec):
    a = spec["allocation"]
    n, r, t = a["nodes"], a["ranks_per_node"], a["threads_per_rank"]
    return {
        "operation": "plan_cpu_mpi", **{k: v for k, v in spec.items() if k != "num_gpus"},
        "allocation_sha256": allocation_digest(a),
        "budget": dict(ranks=n*r, solver_cpus=n*r*t, allocated_cpus=n*(r*t+4),
                       allocated_cpus_per_node=r*t+4, memory_mib=n*a["memory_mib_per_node"],
                       slurm_cpus_per_task=(r*t+4)//r, concurrent_nodes=n*spec["max_workers"]),
        "can_submit": False, "reasons": ["MPI_RUNTIME_UNQUALIFIED"],
    }


@pytest.mark.parametrize("mode", MODES)
@pytest.mark.parametrize("nodes,ranks_per_node", LAYOUTS)
def test_plan_reserve_status_release(monkeypatch, mode, nodes, ranks_per_node):
    calls = []
    saved_spec = None

    def request(self, method, path, *, headers, json_body):
        nonlocal saved_spec
        assert (method, path, headers) == (
            "POST", "/v2/platform/microlab/queue", {SESSION_HEADER: "local-test"})
        calls.append(json_body)
        operation = json_body["operation"]
        if operation == "plan_cpu_mpi":
            spec = {k: v for k, v in json_body.items() if k != "operation"}
            return SimpleNamespace(json=lambda: plan_reply(spec))
        if operation == "reserve_cpu_mpi":
            saved_spec = json_body["spec"]
        hosts = [f"node{i:02}" for i in range(1, nodes + 1)]
        rows = [dict(task_id=17+i, attempt_id=f"attempt_{i}", slurm_job_id=str(1234+i),
                     status="RUNNING", allocated_hosts=hosts, control_host=hosts[0])
                for i in range(saved_spec["max_workers"])]
        reply = dict(operation=operation, request_id=REQUEST, spec=saved_spec, duration_minutes=10,
                     allocation_sha256=allocation_digest(saved_spec["allocation"]),
                     reservations=rows, can_submit=False)
        return SimpleNamespace(json=lambda: reply)

    monkeypatch.setattr(HttpTransport, "request", request)
    project = None if mode == "pcss_runner" else 42
    workers = 2 if mode == "pool" else 1
    plan = fm.plan_microlab_cpu_mpi(
        resources(nodes, ranks_per_node), mode=mode, project_id=project, partition="standard",
        memory_mib_per_node=65536, max_workers=workers, **OPTIONS)
    assert plan["budget"]["ranks"] == nodes*ranks_per_node
    receipt = fm.reserve_microlab_cpu_mpi(plan, request_id=REQUEST, duration_minutes=10, **OPTIONS)
    status = fm.microlab_cpu_mpi_status(REQUEST, **OPTIONS)
    assert status["reservations"] == receipt["reservations"]
    fm.release_microlab_cpu_mpi(REQUEST, reservation=status["reservations"][-1], **OPTIONS)
    assert [r["operation"] for r in calls] == [
        "plan_cpu_mpi", "reserve_cpu_mpi", "status_cpu_mpi", "release_cpu_mpi"]
    assert calls[-1]["task_id"] == 16 + workers


@pytest.mark.parametrize("nodes,ranks_per_node", [
    (0, 1), (16, 1), (1, 2), (5, 2), (10, 2), (15, 2),
    (2, 3), (3, 3), (10, 0), (True, 1), (1, True),
])
def test_invalid_topologies_are_rejected(nodes, ranks_per_node):
    assert not _valid_topology(nodes, ranks_per_node)


@pytest.mark.parametrize("nodes,ranks", [(1, 2), (5, 10), (10, 20), (15, 30), (10, 9), (16, 16)])
def test_solve_receipt_rejects_unsupported_rank_counts(nodes, ranks):
    body = dict(operation="status_cpu_mpi_solve", request_id=REQUEST, task_id=17,
                expected_attempt_id="attempt_1", expected_slurm_job_id="1234", solve_id=SOLVE)
    reply = dict(body, engine="fdm", state="running", nodes=nodes, ranks=ranks, summary=None)
    with pytest.raises(MicroLabPoolError):
        _reply(reply, body, nodes)


@pytest.mark.parametrize("nodes,ranks", [(1, 1), (2, 4), (3, 6), (5, 5), (10, 10), (15, 15)])
def test_solve_receipt_accepts_only_matching_reserved_ranks(nodes, ranks):
    body = dict(operation="status_cpu_mpi_solve", request_id=REQUEST, task_id=17,
                expected_attempt_id="attempt_1", expected_slurm_job_id="1234", solve_id=SOLVE)
    reply = dict(body, engine="fem", state="running", nodes=nodes, ranks=ranks, summary=None)
    assert _reply(reply, body, nodes, ranks) == reply
    with pytest.raises(MicroLabPoolError):
        _reply(reply, body, nodes, ranks + 1)
