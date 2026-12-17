"""Tests for MicroLab Remote Engine Python DSL (19-stage routing + Reserved 30m-7d)."""
from __future__ import annotations

import pytest

import fullmag as fm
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


def test_current_study_pins_the_accepted_policy_revision_and_request_identity() -> None:
    requests = []

    class Transport:
        def request(self, method, path, *, json_body, extra_headers):
            requests.append((method, path, json_body, extra_headers))
            if method == "PUT":
                return {"policy": json_body}
            if path.endswith("/reservations"):
                return {"reservation_id": "warm"}
            return {"run_id": json_body["current_study"]["request_id"]}

    engine = MicroLabRemoteEngine(
        project_id=26,
        device="cpu",
        workspace_project_id="live-1",
        routing=StageRoutingPolicy(stage_overrides={"relax-1": "pcss_reserved"}),
    )
    engine._transport = Transport()
    engine._resolved_handle = "test-handle"
    state = engine.sync_policy()
    state["policy"]["pcss_defaults"]["project_id"] = 99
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
