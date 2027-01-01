import pytest
from test_remote_engine_mpi import client, problem
from fullmag.live.microlab_pool import MicroLabPoolError

def set_reserved_duration(client):
    _, q, _ = client
    original = q.send
    def send(body):
        if body["operation"] == "reserve_cpu_mpi":
            assert body["duration_minutes"] == 30
            body = dict(body, duration_minutes=10)
        result = original(body)
        if "duration_minutes" in result:
            result["duration_minutes"] = 30
        return result
    q.send = send

@pytest.mark.parametrize("mode", ["pcss_reserved", "pcss_runner"])
def test_sequential_reuse(client, tmp_path, mode):
    engine, q, _ = client
    set_reserved_duration(client)
    session = engine.mpi_reservation(mode=mode, checkpoint=tmp_path / "reservation", duration="00:30:00")
    with session:
        first = session.compute(problem("fdm"), engine="fdm", steps=40, result="summary",
                                checkpoint=tmp_path / "first", timeout_s=2, poll_interval_s=.01)
        solve_one = dict(q.solve)
        second = session.compute(problem("fem"), engine="fem", steps=40, result="summary",
                                 checkpoint=tmp_path / "second", timeout_s=2, poll_interval_s=.01)
        solve_two = dict(q.solve)
        assert first["state"] == second["state"] == "succeeded"
        assert q.spec["mode"] == mode
        assert solve_one["solve_id"] != solve_two["solve_id"]
        for key in ("request_id", "task_id", "expected_attempt_id", "expected_slurm_job_id"):
            assert solve_one[key] == solve_two[key]
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("release_cpu_mpi") == 1
    assert q.calls.count("solve_cpu_mpi") == 2

def test_unconfirmed_solve_blocks_release_and_resumes(client, tmp_path):
    engine, q, _ = client
    set_reserved_duration(client)
    session = engine.mpi_reservation(mode="pcss_reserved", checkpoint=tmp_path / "reservation", duration="00:30:00")
    session.open()
    q.lost = "solve_cpu_mpi"
    args = dict(engine="fdm", steps=40, result="summary", checkpoint=tmp_path / "first",
                timeout_s=2, poll_interval_s=.01)
    with pytest.raises(TimeoutError):
        session.compute(problem("fdm"), **args)
    with pytest.raises(MicroLabPoolError, match="unconfirmed"):
        session.release()
    args2 = dict(args, checkpoint=tmp_path / "second")
    with pytest.raises(MicroLabPoolError, match="unconfirmed"):
        session.compute(problem("fdm"), **args2)
    assert session.compute(problem("fdm"), **args)["state"] == "succeeded"
    session.release(timeout_s=2, poll_interval_s=.01)
    assert q.calls.count("solve_cpu_mpi") == 1
    assert q.calls.count("release_cpu_mpi") == 1

def test_personal_on_demand_without_project(client):
    from test_remote_engine_mpi import compute
    engine, q, _ = client
    engine.project_id = None
    engine.sync_policy()
    assert compute(client)["state"] == "succeeded"
    assert q.spec["project_id"] is None
    assert q.spec["mode"] == "pcss_per_compute"

@pytest.mark.parametrize("mode", ["pcss_reserved", "pcss_runner"])
def test_personal_reserved_and_runner_without_project(client, tmp_path, mode):
    engine, q, _ = client
    engine.project_id = None
    engine.sync_policy()
    set_reserved_duration(client)
    with engine.mpi_reservation(mode=mode, checkpoint=tmp_path / "reservation", duration="30m") as session:
        answer = session.compute(problem("fdm"), engine="fdm", steps=40, result="summary",
                                 checkpoint=tmp_path / "first", timeout_s=2, poll_interval_s=.01)
    assert answer["state"] == "succeeded"
    assert q.spec["project_id"] is None
    assert q.spec["mode"] == mode

def test_invalid_legacy_project_cannot_reserve(client):
    from test_remote_engine_mpi import compute
    engine, q, _ = client
    engine.project_id = 32
    engine.sync_policy()
    with pytest.raises(MicroLabPoolError, match="project and partition"):
        compute(client)
    assert q.calls == ["catalog"]

@pytest.mark.parametrize("mode", ["headless", "remote-controlled", "remote", "pool"])
def test_project_mode_reuses_one_mpi_allocation_and_keeps_scope(client, tmp_path, mode):
    engine, q, _ = client
    set_reserved_duration(client)
    with engine.mpi_reservation(mode=mode, checkpoint=tmp_path / "reservation", duration="30m") as session:
        for lane in ("fdm", "fem"):
            answer = session.compute(problem(lane), engine=lane, steps=40, result="summary",
                                     checkpoint=tmp_path / lane, timeout_s=2, poll_interval_s=.01)
            assert answer["state"] == "succeeded" and answer["engine"] == lane
    assert q.spec["project_id"] == 31 and q.spec["mode"] == mode and q.spec["max_workers"] == 1
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("release_cpu_mpi") == 1
    assert q.calls.count("solve_cpu_mpi") == 2


@pytest.mark.parametrize("mode", ["headless", "remote-controlled", "remote", "pool"])
def test_project_modes_require_explicit_scope_before_reserving(client, tmp_path, mode):
    engine, q, _ = client
    engine.project_id = None
    engine.sync_policy()
    with pytest.raises(ValueError, match="project scope"):
        engine.mpi_reservation(mode=mode, checkpoint=tmp_path / "reservation").open()
    assert "reserve_cpu_mpi" not in q.calls
