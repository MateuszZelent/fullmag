"""Offline Study-level contracts. Exercise real SDK checkpoints with an in-memory queue."""
import hashlib
import json
from uuid import uuid4

import pytest

from fullmag.live import microlab_study_bridge as bridge
from fullmag.live import remote_engine_mpi_outputs as outputs
from fullmag.live.microlab_mpi_solve import _lower
from fullmag.live.microlab_pool import MicroLabPoolError
from test_remote_engine_mpi import client, problem

MODES = ("pcss_per_compute", "pcss_reserved", "pcss_runner", "headless", "remote-controlled", "remote", "pool")


def setup_study(client, tmp_path, monkeypatch, mode, count=2):
    engine, q, _ = client
    q.v2_enabled = True
    engine.project_id = None if mode in MODES[:3] else 31
    engine.per_compute_time_limit = "00:30:00"
    engine.reserved_duration_minutes = 30
    engine.cpu_mpi = dict(engine.cpu_mpi, mode=mode)
    engine.sync_policy()
    sid = "session-0123456789abcdef01234567"
    engine.workspace_project_id = sid
    engine._scoped_mpi_bridge = True
    policy = engine._synced_policy
    policy["stage_override_session_id"] = sid
    monkeypatch.setattr(engine, "state", lambda: dict(session_policies={sid: policy},
                        auth_preflight=dict(username=q.username, signed_in=True)))
    monkeypatch.setattr(engine, "__exit__", lambda *_: None)
    monkeypatch.setattr(bridge, "read_only_client", lambda *_: (engine, mode))
    monkeypatch.setattr(outputs, "fetch", lambda *args, **kwargs: {})
    monkeypatch.setattr("time.sleep", lambda _: None)
    uid = str(uuid4())
    parent = tmp_path / ("hybrid-" + uid)
    directory = parent / "mpi-lease"
    directory.mkdir(mode=0o700, parents=True)
    obj = problem("fdm")
    model = _lower(obj, "fdm", 40, force_spatial=True)
    engine._prepared_spatial_mpi = (obj, "fdm", 40, model)

    def envelope(index):
        return dict(schema=bridge.SCHEMA, run_id=uid, scene_sha256="b"*64, policy=policy,
                    local_api_url="http://localhost:3283", session_handle="local-handle",
                    workspace_project_id=sid, study_lease=dict(directory=str(directory),
                    stage_index=index, stage_count=count))

    def solve(index, previous=None, resume=False):
        root = parent / f"stage_{index:02d}_run" / "mpi-attempt"
        checkpoint = root / "mpi" / "checkpoint"
        checkpoint.mkdir(parents=True, mode=0o700, exist_ok=True)
        request = dict(envelope(index), output_directory=str(root), resume=resume)
        if previous:
            folder = root / "handoff"
            folder.mkdir(mode=0o700, exist_ok=True)
            data = json.dumps(previous).encode()
            (folder / "mpi.json").write_bytes(data)
            request["handoff"] = dict(stage_index=index-1, files={"mpi.json": hashlib.sha256(data).hexdigest()})
        return bridge._study_solve(request, engine, mode, obj, model, checkpoint)

    return solve, envelope, q, directory


@pytest.mark.parametrize("mode", MODES)
def test_one_lease_per_study_across_distinct_solve_checkpoints(client, tmp_path, monkeypatch, mode):
    solve, _, q, _ = setup_study(client, tmp_path, monkeypatch, mode, 3)
    a = solve(0)
    b = solve(1, a)
    assert q.calls.count("reserve_cpu_mpi") == 1 and "release_cpu_mpi" not in q.calls
    c = solve(2, b)
    assert q.spec["mode"] == mode and q.calls.count("reserve_cpu_mpi") == 1
    assert q.calls.count("solve_cpu_mpi") == 3 and q.calls.count("release_cpu_mpi") == 1
    for key in ("request_id", "task_id", "expected_attempt_id", "expected_slurm_job_id"):
        assert a[key] == b[key] == c[key]
    assert len({a["solve_id"], b["solve_id"], c["solve_id"]}) == 3


def test_release_only_never_reserves_or_resubmits(client, tmp_path, monkeypatch):
    solve, envelope, q, _ = setup_study(client, tmp_path, monkeypatch, "headless")
    solve(0)
    for _ in range(2):
        with pytest.raises(bridge.BridgeCancelled):
            bridge.execute(dict(envelope(0), release_only=True))
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("solve_cpu_mpi") == q.calls.count("release_cpu_mpi") == 1


@pytest.mark.parametrize("fault", ["missing", "foreign", "worker", "order", "changed_count", "changed_solve"])
def test_continuation_does_not_replace_lost_or_foreign_lease(client, tmp_path, monkeypatch, fault):
    solve, _, q, directory = setup_study(client, tmp_path, monkeypatch, "remote", 3)
    a = solve(0)
    if fault == "missing":
        (directory / "lease" / "request.json").unlink()
    if fault == "foreign":
        a["request_id"] = str(uuid4())
    if fault == "changed_solve":
        a["solve_id"] = str(uuid4())
    if fault == "worker":
        q.change = dict(slurm_job_id="2222")
    if fault == "changed_count":
        (directory / "binding.json").write_text("{}")
    with pytest.raises((ValueError, MicroLabPoolError)):
        solve(2 if fault == "order" else 1, a)
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("solve_cpu_mpi") == 1


def test_uncertain_solve_requires_original_checkpoint_before_release(client, tmp_path, monkeypatch):
    solve, envelope, q, _ = setup_study(client, tmp_path, monkeypatch, "pool")
    q.lost = "solve_cpu_mpi"
    with pytest.raises(TimeoutError):
        solve(0)
    with pytest.raises(MicroLabPoolError):
        bridge.execute(dict(envelope(0), release_only=True))
    assert "release_cpu_mpi" not in q.calls
    a = solve(0, resume=True)
    solve(1, a)
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("release_cpu_mpi") == 1
    assert q.calls.count("solve_cpu_mpi") == 2


def test_release_only_confirms_expired_worker_without_reserving(client, tmp_path, monkeypatch):
    solve, envelope, q, directory = setup_study(client, tmp_path, monkeypatch, "headless")
    solve(0)
    q.change = dict(status="TIMEOUT", allocated_hosts=[], control_host=None)
    with pytest.raises(bridge.BridgeCancelled):
        bridge.execute(dict(envelope(0), release_only=True))
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("solve_cpu_mpi") == 1
    assert "release_cpu_mpi" not in q.calls
    assert (directory / "lease/released.json").is_file()


def test_download_failure_releases_confirmed_worker(client, tmp_path, monkeypatch):
    solve, _, q, _ = setup_study(client, tmp_path, monkeypatch, "pool")

    def fail(*args, **kwargs):
        raise TimeoutError("artifacts unavailable")

    monkeypatch.setattr(outputs, "fetch", fail)
    with pytest.raises(bridge.ReleasedFailure):
        solve(0)
    assert q.calls.count("release_cpu_mpi") == q.calls.count("solve_cpu_mpi") == 1


def test_stop_after_lost_reply_does_not_depend_on_fields(client, tmp_path, monkeypatch):
    solve, _, q, directory = setup_study(client, tmp_path, monkeypatch, "pool")
    q.lost = "solve_cpu_mpi"
    with pytest.raises(TimeoutError):
        solve(0)
    (directory.parent / "stage_00_run/mpi-attempt/mpi/cancel").touch()
    monkeypatch.setattr(outputs, "fetch", lambda *args, **kwargs: pytest.fail("download on Stop"))
    with pytest.raises(bridge.BridgeCancelled):
        solve(0, resume=True)
    assert q.calls.count("release_cpu_mpi") == q.calls.count("solve_cpu_mpi") == 1
