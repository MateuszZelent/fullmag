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
