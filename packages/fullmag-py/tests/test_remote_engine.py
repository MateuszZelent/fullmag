"""Tests for MicroLab Remote Engine Python DSL (19-stage routing + Reserved 30m-7d)."""
from __future__ import annotations

import json

import pytest

import fullmag as fm
from fullmag.client._transport import HttpResponse, HttpTransport
from fullmag.live.remote_engine import (
    COMPUTE_STAGE_CATALOG,
    PIPELINE_INPUT_NODE_KINDS,
    MicroLabRemoteEngine,
    StageRoutingPolicy,
    parse_reserved_duration_minutes,
)


def test_canonical_stage_catalog_counts_and_pool_flags() -> None:
    assert len(COMPUTE_STAGE_CATALOG) == 19
    assert len(PIPELINE_INPUT_NODE_KINDS) == 14
    kinds = {entry["stage_kind"] for entry in COMPUTE_STAGE_CATALOG}
    assert len(kinds) == 19
    assert kinds.isdisjoint(PIPELINE_INPUT_NODE_KINDS)
    assert {"mesh", "relax", "run", "eigenmodes", "floquet_stability", "parameter_sweep"} <= kinds
    by_kind = {entry["stage_kind"]: entry for entry in COMPUTE_STAGE_CATALOG}
    assert by_kind["eigenmodes"]["supports_pool"] is True
    assert by_kind["floquet_stability"]["supports_pool"] is True
    assert by_kind["hysteresis"]["supports_pool"] is False
    assert by_kind["mesh"]["supports_pool"] is False


def test_reserved_duration_parser_enforces_30m_to_7d_bounds() -> None:
    assert parse_reserved_duration_minutes("30m") == 30
    assert parse_reserved_duration_minutes("00:30:00") == 30
    assert parse_reserved_duration_minutes("4h") == 240
    assert parse_reserved_duration_minutes("7d") == 10080
    assert parse_reserved_duration_minutes("168:00:00") == 10080
    with pytest.raises(ValueError):
        parse_reserved_duration_minutes("15m")
    with pytest.raises(ValueError):
        parse_reserved_duration_minutes("8d")
    with pytest.raises(ValueError):
        parse_reserved_duration_minutes("168:01:00")


def test_stage_routing_policy_roundtrip_and_python_export() -> None:
    policy = StageRoutingPolicy(
        default="local",
        local_lane="fem_gpu",
        transfer_mode="smart_sync",
        stage_kind_routes={"eigenmodes": "pcss_per_compute", "run": "pcss_reserved"},
        stage_overrides={"stage-03": "pcss_reserved"},
    )
    assert policy.resolve("mesh") == "local"
    assert policy.resolve("eigenmodes") == "pcss_per_compute"
    assert policy.resolve("eigenmodes", stage_id="stage-03") == "pcss_reserved"

    wire = policy.to_dict()
    assert len(wire["stage_kind_routes"]) == 19
    restored = StageRoutingPolicy.from_dict(wire)
    assert restored.resolve("eigenmodes") == "pcss_per_compute"
    assert restored.resolve("eigenmodes", stage_id="stage-03") == "pcss_reserved"
    assert restored.local_lane == "fem_gpu"

    code = policy.to_python_code()
    assert "fm.StageRoutingPolicy" in code
    assert '"eigenmodes": \'pcss_per_compute\'' in code or "'eigenmodes': 'pcss_per_compute'" in code


def test_remote_engine_enforces_gpu_fail_closed_partition_rule() -> None:
    with pytest.raises(fm.ExecutionLaneViolationError):
        MicroLabRemoteEngine(device="gpu", partition="proxima-cpu")
    with pytest.raises(fm.ExecutionLaneViolationError):
        MicroLabRemoteEngine(device="gpu", partition="standard")

    engine = fm.remote_engine(device="gpu", partition="proxima", reserved_duration="3d")
    assert engine.reserved_duration_minutes == 4320
    assert engine.partition == "proxima"


def test_cpu_resources_and_temporary_result_contract() -> None:
    assert MicroLabRemoteEngine(device="cpu").partition == "standard"
    with pytest.raises(fm.ExecutionLaneViolationError):
        MicroLabRemoteEngine(device="cpu", partition="proxima")
    for args in (
        {"num_cpus": 3},
        {"num_cpus": 129},
        {"memory_gb": 1025},
        {"pool_max_workers": 33},
        {"per_compute_time_limit": "168:00:01"},
        {"project_id": 0},
    ):
        with pytest.raises(ValueError):
            MicroLabRemoteEngine(**args)
    with pytest.raises(ValueError):
        StageRoutingPolicy(transfer_mode="metadata_only")


def _response(value):
    return HttpResponse(200, {"content-type": "application/json"}, json.dumps(value).encode())


def test_cpu_mpi_remote_engine_uses_actual_transport_and_device_session(monkeypatch):
    from fullmag.live.microlab_pool import MICROLAB_CLI_TOKEN_ENV, MICROLAB_SESSION_ENV, SESSION_HEADER

    for key in (MICROLAB_SESSION_ENV, MICROLAB_CLI_TOKEN_ENV):
        monkeypatch.delenv(key, raising=False)
    calls = []

    def send(self, method, path, body, headers, timeout, deadline):
        calls.append((method, path))
        value = json.loads(body)
        if path.endswith("/session"):
            assert value == {"device_login": True}
            assert headers["Origin"] == "http://127.0.0.1:3283"
            assert headers["Sec-Fetch-Site"] == "same-origin"
            reply = {"session_handle": "test-handle"}
        else:
            assert headers[SESSION_HEADER] == "test-handle"
            if path.endswith("/policy"):
                assert value["pcss_defaults"]["cpu_mpi"]["nodes"] == 5
                reply = {"policy": value}
            elif path.endswith("/plan"):
                reply = {"ready": False, "cpu_mpi_allocation": engine.cpu_mpi_allocation()}
            else:
                pytest.fail("Planning must not submit or reserve a worker")
        return HttpResponse(200, {"content-type": "application/json"}, json.dumps(reply).encode())

    monkeypatch.setattr(HttpTransport, "_send_once", send)
    engine = fm.remote_engine(local_api_url="http://127.0.0.1:3283", device="cpu",
        partition="standard", num_cpus=6, memory_gb=24,
        cpu_mpi={"nodes": 5, "ranks_per_node": 1, "fabric": "infiniband_required"})
    with engine:
        assert not engine.plan_stages([{"stage_id": "step", "stage_kind": "run"}])["ready"]
    assert [method for method, _ in calls] == ["POST", "PUT", "POST"]
    assert engine._transport is None


def test_current_study_pins_the_accepted_policy_revision_and_request_identity() -> None:
    requests = []

    class Transport:
        def request(self, method, path, *, json_body, headers):
            requests.append((method, path, json_body, headers))
            if method == "PUT":
                return _response({"policy": {"pcss_defaults": {"project_id": 88}},
                                  "session_policies": {"live-1": json_body}})
            if path.endswith("/reservations"):
                return _response({"reservation_id": "warm"})
            return _response({"run_id": json_body["current_study"]["request_id"]})

    engine = MicroLabRemoteEngine(
        project_id=26,
        device="cpu",
        workspace_project_id="live-1",
        routing=StageRoutingPolicy(stage_overrides={"relax-1": "pcss_reserved"}),
    )
    engine._transport = Transport()
    engine._resolved_handle = "test-handle"
    state = engine.sync_policy()
    state["session_policies"]["live-1"]["pcss_defaults"]["project_id"] = 99
    with pytest.raises(ValueError, match="session"):
        engine.run_current_study("Test", session_id="live-2", scene_revision=1)
    rid = "2ee28cf9-887c-4c00-b7c2-d1711af2d1f6"
    engine.reserve(request_id=rid)
    assert requests[-1][2]["request_id"] == rid
    key = "38678556-dc3f-4fb9-a35c-a06e96646140"
    for _ in range(2):
        result = engine.run_current_study(
            "Study", session_id="live-1", scene_revision=0, request_id=key
        )
        assert result["run_id"] == key
    assert requests[-2] == requests[-1]
    method, path, body, headers = requests[-1]
    assert (method, path) == ("POST", "/v2/platform/microlab/remote-engine/runs")
    assert set(headers.values()) == {"test-handle"}
    assert body["expected_policy"]["pcss_defaults"]["project_id"] == 26
    assert body["expected_policy"]["stage_override_session_id"] == "live-1"
    assert body["workspace_project_id"] == "live-1"
    assert body["reservation_id"] == "warm"
    assert body["current_study"] == {
        "session_id": "live-1", "scene_revision": 0, "request_id": key,
    }
    assert "stages" not in body
    for invalid in (-1, True, 1.5):
        with pytest.raises(ValueError):
            engine.run_current_study("Test", session_id="live-1", scene_revision=invalid)
    with pytest.raises(ValueError):
        engine.run_current_study("Test", session_id="live-1", scene_revision=1, request_id="x")
    assert len(requests) == 4


@pytest.mark.parametrize("nodes,ranks", [(n, 1) for n in range(1, 16)] + [(2, 2), (3, 2)])
def test_cpu_mpi_preferences_derive_per_node_allocation(nodes, ranks):
    mpi = {"nodes": nodes, "ranks_per_node": ranks, "fabric": "infiniband_required"}
    engine = fm.remote_engine(device="cpu", partition="proxima-cpu",
                              num_cpus=24, memory_gb=64, cpu_mpi=mpi)
    assert engine.cpu_mpi_allocation() == {
        "schema": "fullmag.microlab.cpu_mpi.v1", "fabric": "infiniband_required",
        "nodes": nodes, "ranks_per_node": ranks, "threads_per_rank": 24 // ranks,
        "memory_mib_per_node": 65536,
    }
    mpi["nodes"] = 99
    assert engine.cpu_mpi_allocation()["nodes"] == nodes


@pytest.mark.parametrize("options", [
    {"cpu_mpi": {"nodes": 0, "ranks_per_node": 1, "fabric": "infiniband_required"}},
    {"cpu_mpi": {"nodes": 16, "ranks_per_node": 1, "fabric": "infiniband_required"}},
    {"cpu_mpi": {"nodes": 10, "ranks_per_node": 2, "fabric": "infiniband_required"}},
    {"cpu_mpi": {"nodes": True, "ranks_per_node": 1, "fabric": "infiniband_required"}},
    {"cpu_mpi": {"nodes": 2, "ranks_per_node": 0, "fabric": "infiniband_required"}},
    {"cpu_mpi": {"nodes": 2, "ranks_per_node": 2, "fabric": "auto"}},
    {"cpu_mpi": {"nodes": 2, "ranks_per_node": 2, "fabric": "infiniband_required"}, "num_cpus": 7},
    {"cpu_mpi": {"nodes": 1, "ranks_per_node": 1, "fabric": "infiniband_required"}, "num_cpus": 5},
    {"cpu_mpi": {"nodes": 1, "ranks_per_node": 1, "fabric": "infiniband_required"}, "num_cpus": 125},
    {"cpu_mpi": {"nodes": 1, "ranks_per_node": 1, "fabric": "infiniband_required"}, "memory_gb": 23},
    {"cpu_mpi": {"nodes": 1, "ranks_per_node": 1, "fabric": "infiniband_required"}, "device": "auto"},
])
def test_cpu_mpi_preferences_reject_invalid_intent(options):
    with pytest.raises((ValueError, fm.ExecutionLaneViolationError)):
        fm.remote_engine(**{"device": "cpu", **options})


def test_cpu_mpi_policy_echo_and_plan_are_bound_and_legacy_workers_blocked():
    from fullmag.live.microlab_pool import MicroLabPoolError

    engine = fm.remote_engine(device="cpu", num_cpus=16, memory_gb=32,
                              cpu_mpi={"nodes": 10, "ranks_per_node": 1,
                                       "fabric": "infiniband_required"})
    class Transport:
        calls = []
        bad = False

        def request(self, method, path, **kwargs):
            self.calls.append(path)
            if path.endswith("/policy"):
                policy = kwargs["json_body"]
                return _response({"policy": policy if not self.bad else {"pcss_defaults": {}}})
            if path.endswith("/plan"):
                return _response({"cpu_mpi_allocation": engine.cpu_mpi_allocation() if not self.bad else {}})
            pytest.fail("Legacy worker request must not be sent")

    transport = Transport()
    engine._transport = transport
    engine._resolved_handle = "test-session"
    assert engine.sync_policy()["policy"]["pcss_defaults"]["cpu_mpi"]["nodes"] == 10
    assert engine.plan_stages([])["cpu_mpi_allocation"]["nodes"] == 10
    with pytest.raises(MicroLabPoolError, match="does not support CPU MPI"):
        engine.reserve(project_id=1)
    with pytest.raises(MicroLabPoolError, match="does not support CPU MPI"):
        engine.attach_reservation("existing")
    transport.bad = True
    with pytest.raises(MicroLabPoolError, match="incompatible CPU MPI policy"):
        engine.sync_policy()
    with pytest.raises(MicroLabPoolError, match="incompatible CPU MPI allocation"):
        engine.plan_stages([])
    assert len(transport.calls) == 4
    with pytest.raises(MicroLabPoolError, match="sync_policy"):
        engine.run_current_study("Study", session_id="study", scene_revision=1)


@pytest.mark.parametrize("changed", ["project", "rank_type"])
def test_cpu_mpi_rejects_mismatched_policy_identity(changed):
    from fullmag.live.microlab_pool import MicroLabPoolError

    engine = fm.remote_engine(project_id=31, device="cpu", num_cpus=6, memory_gb=24,
                              cpu_mpi={"nodes": 5, "ranks_per_node": 1,
                                       "fabric": "infiniband_required"})

    class Transport:
        def request(self, method, path, **kwargs):
            from copy import deepcopy
            policy = deepcopy(kwargs["json_body"])
            defaults = policy["pcss_defaults"]
            if changed == "project":
                defaults["project_id"] += 1
            else:
                defaults["cpu_mpi"]["ranks_per_node"] = True
            return _response({"policy": policy})

    engine._transport = Transport()
    engine._resolved_handle = "test-session"
    with pytest.raises(MicroLabPoolError, match="incompatible CPU MPI policy"):
        engine.sync_policy()
