"""Cross-language MicroLab CPU plans must not submit or retry single-node jobs."""
import json
from pathlib import Path
from types import SimpleNamespace

import pytest

import fullmag as fm
from fullmag.client._transport import HttpTransport
from fullmag.live.microlab_pool import MicroLabAuthenticationError, MicroLabPoolError, SESSION_HEADER

VECTORS = Path(__file__).resolve().parents[3] / "docs/specs/fixtures/microlab"


def resources(ranks=4, *, target=None, ram=None):
    return fm.ComputeResources(
        target=target or fm.ComputeTarget(kind="pool", id="cpu-test"),
        cpu=fm.CpuResources(threads=8),
        ram=ram or fm.MemoryReservation(),
        parallelism=fm.DistributedResources(ranks=ranks, ranks_per_node=2, threads_per_rank=8),
    )


def plan(request=None, **options):
    kwargs = dict(
        mode="pcss_runner", project_id=None, partition="standard",
        session_handle="test-session", memory_mib_per_node=65536,
        local_api_url="http://127.0.0.1:8081",
    )
    return fm.plan_microlab_cpu_mpi(request or resources(), **{**kwargs, **options})


@pytest.mark.parametrize("nodes", [2, 3])
def test_one_authenticated_command_matches_microlab(monkeypatch, nodes):
    vector = json.loads((VECTORS / f"cpu_mpi_{nodes}x2.json").read_text())
    calls = []

    def request(self, method, path, *, headers, json_body):
        calls.append((method, path, headers, json_body))
        return SimpleNamespace(json=lambda: vector["reply"])

    monkeypatch.setattr(HttpTransport, "request", request)
    req = vector["request"]
    spec = resources(nodes * 2)
    before = spec.to_ir()
    result = plan(
        spec, mode=req["mode"], partition=req["partition"], project_id=req["project_id"],
        max_workers=req["max_workers"],
    )
    assert calls == [("POST", "/v2/platform/microlab/queue",
                      {SESSION_HEADER: "test-session"}, req)]
    assert result == vector["reply"] and not result["can_submit"]
    assert spec.to_ir() == before


@pytest.mark.parametrize("options", [
    {"request": resources(5)}, {"request": resources(8)},
    {"request": resources(target=fm.ComputeTarget())},
    {"request": fm.ComputeResources()},
    {"request": resources(ram=fm.MemoryReservation(reservation_bytes=200 * 1024**3))},
    {"partition": "proxima"}, {"memory_mib_per_node": 64001}, {"memory_mib_per_node": True},
    {"max_workers": 2}, {"mode": "remote"}, {"mode": "local"}, {"project_id": True},
    {"local_api_url": "http://example.org"},
])
def test_incompatible_intent_fails_before_network(monkeypatch, options):
    monkeypatch.setattr(HttpTransport, "request", lambda *_a, **_kw: pytest.fail("unexpected network"))
    with pytest.raises(ValueError):
        plan(**options)


def test_no_session_no_credentials_or_fallback(monkeypatch):
    monkeypatch.delenv("FULLMAG_MICROLAB_SESSION", raising=False)
    monkeypatch.setattr(HttpTransport, "request", lambda *_a, **_kw: pytest.fail("unexpected network"))
    with pytest.raises(MicroLabAuthenticationError):
        plan(session_handle=None)


@pytest.mark.parametrize("replacement", [
    {"operation": "enqueue"}, {"can_submit": True}, {"mode": "headless"},
    {"allocation_sha256": "0"*64}, {"budget": {"ranks": 1}}, {"reasons": []},
    {"allocation": {"nodes": 1}}, {"project_id": 42}, {"unexpected": True},
])
def test_incompatible_server_cannot_grant_submission(monkeypatch, replacement):
    reply = json.loads((VECTORS / "cpu_mpi_2x2.json").read_text())["reply"]
    monkeypatch.setattr(HttpTransport, "request", lambda *_a, **_kw:
                        SimpleNamespace(json=lambda: {**reply, **replacement}))
    with pytest.raises(MicroLabPoolError):
        plan()

RESERVATION = json.loads((VECTORS / "cpu_mpi_reservation.json").read_text())


def test_reserve_inspect_and_release_one_attempt(monkeypatch):
    plan_reply = json.loads((VECTORS / "cpu_mpi_2x2.json").read_text())["reply"]
    vector = RESERVATION
    request_id = vector["request"]["request_id"]
    options = dict(session_handle="demo", local_api_url="http://localhost:8081")
    calls = []

    def request(self, method, path, *, headers, json_body):
        calls.append(json_body)
        assert headers == {SESSION_HEADER: "demo"}
        return SimpleNamespace(json=lambda: {**vector["reply"], "operation": json_body["operation"]})

    monkeypatch.setattr(HttpTransport, "request", request)
    result = fm.reserve_microlab_cpu_mpi(plan_reply, request_id=request_id, duration_minutes=10, **options)
    assert result == vector["reply"]
    row = fm.microlab_cpu_mpi_status(request_id, **options)["reservations"][0]
    fm.release_microlab_cpu_mpi(request_id, reservation=row, **options)
    assert calls == [
        vector["request"], {"operation": "status_cpu_mpi", "request_id": request_id},
        {"operation": "release_cpu_mpi", "request_id": request_id,
         "task_id": 17, "expected_attempt_id": row["attempt_id"], "expected_slurm_job_id": "1234"},
    ]


def test_optional_checkout_provenance_is_validated():
    from fullmag.live.microlab_cpu_mpi import _valid_task

    task = RESERVATION["reply"]["reservations"][0]
    checkout = {"commit": "a" * 40, "release": "a" * 12 + "-" + "b" * 20, "sif_sha256": "c" * 64}
    assert _valid_task(task, 2)
    assert _valid_task({**task, "fullmag_checkout": None}, 2)
    assert _valid_task({**task, "fullmag_checkout": checkout}, 2)
    assert not _valid_task({**task, "fullmag_checkout": {**checkout, "release": "d" * 12 + "-" + "b" * 20}}, 2)
    assert not _valid_task({**task, "fullmag_checkout": {**checkout, "sif_sha256": "invalid"}}, 2)
    assert not _valid_task({**task, "fullmag_checkout": {**checkout, "extra": True}}, 2)


@pytest.mark.parametrize("change", [
    {"control_host": "stranger"}, {"allocated_hosts": ["node01"]},
    {"allocated_hosts": ["node02", "node02.local"]}, {"slurm_job_id": None},
    {"task_id": True}, {"attempt_id": ""}, {"status": "RUNNING", "allocated_hosts": []},
])
def test_bad_reservation_reply_does_not_retry(monkeypatch, change):
    vector = RESERVATION
    calls = []

    def request(self, method, path, *, headers, json_body):
        calls.append(json_body)
        reply = vector["reply"]
        return SimpleNamespace(json=lambda: {
            **reply, "reservations": [{**reply["reservations"][0], **change}],
        })

    monkeypatch.setattr(HttpTransport, "request", request)
    with pytest.raises(MicroLabPoolError):
        fm.reserve_microlab_cpu_mpi(
            json.loads((VECTORS / "cpu_mpi_2x2.json").read_text())["reply"],
            request_id=vector["request"]["request_id"], duration_minutes=10,
            local_api_url="http://localhost:8081", session_handle="demo",
        )
    assert calls == [vector["request"]]


def test_changed_plan_refused_before_any_reservation(monkeypatch):
    monkeypatch.setattr(HttpTransport, "request", lambda *_a, **_kw: pytest.fail("unexpected network"))
    reply = json.loads((VECTORS / "cpu_mpi_2x2.json").read_text())["reply"]
    reply["budget"]["allocated_cpus"] -= 1
    with pytest.raises(ValueError):
        fm.reserve_microlab_cpu_mpi(reply, request_id=RESERVATION["request"]["request_id"],
                                    duration_minutes=10, session_handle="demo")
