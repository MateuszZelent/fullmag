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
