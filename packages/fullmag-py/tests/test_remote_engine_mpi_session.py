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


@pytest.mark.parametrize("mode", ["pcss_per_compute", "pcss_reserved", "pcss_runner",
                                 "headless", "remote-controlled", "remote", "pool"])
def test_scoped_study_reopens_same_lease_across_stages(client, tmp_path, monkeypatch, mode):
    engine, q, _ = client
    if mode in ("pcss_per_compute", "pcss_reserved", "pcss_runner"):
        engine.project_id = None
        engine._synced_policy["pcss_defaults"].pop("project_id", None)
    engine.cpu_mpi["mode"] = mode
    engine._synced_policy["pcss_defaults"]["cpu_mpi"]["mode"] = mode
    engine.workspace_project_id = "study-session"
    engine._scoped_mpi_bridge = True
    engine._synced_policy["stage_override_session_id"] = "study-session"
    monkeypatch.setattr(engine, "state", lambda: {
        "session_policies": {"study-session": engine._synced_policy},
        "auth_preflight": {"signed_in": True, "username": q.username}})
    for index in range(2):
        session = engine.mpi_reservation(mode=mode, checkpoint=tmp_path / "lease",
                                         duration=None if mode == "pcss_per_compute" else 30, model_version=1)
        session.open(timeout_s=2, poll_interval_s=.01)
        answer = session.compute(problem("fdm"), engine="fdm", steps=40, result="summary",
                                 checkpoint=tmp_path / f"stage-{index}", timeout_s=2, poll_interval_s=.01)
        assert answer["state"] == "succeeded"
        if index == 0:
            first = dict(q.solve)
        else:
            assert q.solve["solve_id"] != first["solve_id"]
            for key in ("request_id", "task_id", "expected_attempt_id", "expected_slurm_job_id"):
                assert q.solve[key] == first[key]
            session.release(timeout_s=2, poll_interval_s=.01)
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("release_cpu_mpi") == 1
    assert q.calls.count("solve_cpu_mpi") == 2
    assert q.duration == (10 if mode == "pcss_per_compute" else 30)

def test_personal_compute_lease_requires_exact_private_scope(client, tmp_path):
    engine, q, _ = client
    with pytest.raises(ValueError, match="reusable"):
        engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease", duration=30)
    engine._scoped_mpi_bridge = True
    engine.workspace_project_id = "one"
    engine._synced_policy["stage_override_session_id"] = "other"
    with pytest.raises(ValueError, match="reusable"):
        engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease", duration=30)
    engine._synced_policy["stage_override_session_id"] = "one"
    with pytest.raises(ValueError, match="duration"):
        engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease", duration=45)
    assert not q.calls

def test_scoped_failed_stage_releases_without_a_new_reservation(client, tmp_path, monkeypatch):
    engine, q, _ = client
    engine.project_id = None
    engine._synced_policy["pcss_defaults"].pop("project_id", None)
    engine.workspace_project_id = "study-session"
    engine._scoped_mpi_bridge = True
    engine._synced_policy["stage_override_session_id"] = "study-session"
    monkeypatch.setattr(engine, "state", lambda: {
        "session_policies": {"study-session": engine._synced_policy},
        "auth_preflight": {"signed_in": True, "username": q.username}})
    def fail(op, reply):
        if op == "status_cpu_mpi_solve":
            reply.update(state="failed", summary=None)
    q.modify = fail
    session = engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease",
                                    duration=10, model_version=1)
    session.open(timeout_s=2, poll_interval_s=.01)
    result = session.compute(problem("fdm"), engine="fdm", steps=40, result="summary",
                             checkpoint=tmp_path / "stage", timeout_s=2, poll_interval_s=.01)
    assert result["state"] == "failed"
    session.release(timeout_s=2, poll_interval_s=.01)
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("release_cpu_mpi") == 1

def test_private_scope_is_rechecked_before_open(client, tmp_path):
    engine, q, _ = client
    engine._scoped_mpi_bridge = True
    engine.workspace_project_id = "one"
    engine._synced_policy["stage_override_session_id"] = "one"
    session = engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease", duration=10)
    engine.workspace_project_id = "other"
    with pytest.raises(MicroLabPoolError, match="scope"):
        session.open(timeout_s=2, poll_interval_s=.01)
    assert not q.calls


def test_scoped_reservation_cannot_change_the_selected_mode(client, tmp_path):
    engine, q, _ = client
    engine._scoped_mpi_bridge = True
    engine.workspace_project_id = "one"
    engine._synced_policy["stage_override_session_id"] = "one"
    engine.cpu_mpi["mode"] = "pcss_runner"
    engine._synced_policy["pcss_defaults"]["cpu_mpi"]["mode"] = "pcss_runner"
    session = engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease", duration=10)
    with pytest.raises(MicroLabPoolError, match="mode"):
        session.open(timeout_s=2, poll_interval_s=.01)
    assert not q.calls

@pytest.mark.parametrize(("limit", "minutes"), [("00:01:00", 1), ("00:10:00", 10),
                                                  ("01:15:00", 75), ("168:00:00", 10080)])
def test_private_compute_duration_is_exact(client, tmp_path, limit, minutes):
    engine, q, _ = client
    engine._scoped_mpi_bridge = True
    engine.workspace_project_id = "one"
    engine._synced_policy["stage_override_session_id"] = "one"
    engine.per_compute_time_limit = limit
    for explicit in (None, minutes):
        session = engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease",
                                         duration=explicit)
        assert session.duration == minutes
    for invalid in (minutes + 1, True, limit):
        with pytest.raises(ValueError):
            engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease", duration=invalid)
    assert not q.calls

@pytest.mark.parametrize("limit", ["00:00:00", "00:10:01", "00:60:00", "168:01:00"])
def test_private_compute_duration_rejects_invalid_limits(client, tmp_path, limit):
    engine, q, _ = client
    engine._scoped_mpi_bridge = True
    engine.workspace_project_id = "one"
    engine._synced_policy["stage_override_session_id"] = "one"
    engine.per_compute_time_limit = limit
    with pytest.raises(ValueError):
        engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease")
    assert not q.calls


def _study_scope(engine, q, monkeypatch, mode):
    if mode in ("pcss_per_compute", "pcss_reserved", "pcss_runner"):
        engine.project_id = None
        engine._synced_policy["pcss_defaults"].pop("project_id", None)
    engine.cpu_mpi["mode"] = mode
    engine._synced_policy["pcss_defaults"]["cpu_mpi"]["mode"] = mode
    engine.workspace_project_id = "study-session"
    engine._scoped_mpi_bridge = True
    engine._synced_policy["stage_override_session_id"] = "study-session"
    monkeypatch.setattr(engine, "state", lambda: {
        "session_policies": {"study-session": engine._synced_policy},
        "auth_preflight": {"signed_in": True, "username": q.username}})


@pytest.mark.parametrize("mode", ["pcss_per_compute", "pcss_reserved", "pcss_runner",
                                 "headless", "remote-controlled", "remote", "pool"])
@pytest.mark.parametrize("job", [None, "12345"])
def test_scoped_cancel_queued_without_waiting_for_running(client, tmp_path, monkeypatch, mode, job):
    engine, q, _ = client
    _study_scope(engine, q, monkeypatch, mode)
    q.worker.update(status="PENDING", slurm_job_id=job, allocated_hosts=[], control_host=None)
    original = q.send
    def send(body):
        if body["operation"] == "release_cpu_mpi" and job is None:
            assert body["expected_slurm_job_id"] is None
            answer = original(dict(body, expected_slurm_job_id="12345"))
            answer["reservations"][0]["slurm_job_id"] = None
            return answer
        return original(body)
    q.send = send
    session = engine.mpi_reservation(mode=mode, checkpoint=tmp_path / "lease",
                                     duration=None if mode == "pcss_per_compute" else 30)
    session._study_cancelled = lambda: True
    session._study_solve_root = tmp_path / "solve"
    session.open(timeout_s=2, poll_interval_s=.01)
    assert session.cancelled and session.released
    import json
    placement = json.loads((tmp_path / "lease" / "placement.json").read_text())
    released = json.loads((tmp_path / "lease" / "released.json").read_text())
    assert placement["reservations"][0]["status"] == "PENDING"
    assert released["reservations"][0]["status"] == "CANCELLED"
    assert released["reservations"][0]["slurm_job_id"] == job
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("release_cpu_mpi") == 1
    assert "solve_cpu_mpi" not in q.calls
    with pytest.raises(MicroLabPoolError):
        session.compute(problem("fdm"), engine="fdm", steps=40, result="summary", checkpoint=tmp_path / "solve")
    reopened = engine.mpi_reservation(mode=mode, checkpoint=tmp_path / "lease",
                                     duration=None if mode == "pcss_per_compute" else 30)
    reopened._study_cancelled = lambda: True
    reopened.open(timeout_s=2, poll_interval_s=.01, reconcile=True)
    reopened.release(timeout_s=2, poll_interval_s=.01, reconcile=True)
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("release_cpu_mpi") == 1


@pytest.mark.parametrize("status", ["submission_unknown", "placement_unconfirmed", "cancellation_unconfirmed", "ERROR"])
def test_cancel_does_not_release_unknown_handoff(client, tmp_path, monkeypatch, status):
    engine, q, _ = client
    _study_scope(engine, q, monkeypatch, "pcss_per_compute")
    q.worker.update(status=status, slurm_job_id=None, allocated_hosts=[], control_host=None)
    session = engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease")
    session._study_cancelled = lambda: True
    with pytest.raises(MicroLabPoolError):
        session.open(timeout_s=2, poll_interval_s=.01)
    assert q.calls.count("reserve_cpu_mpi") == 1
    assert "release_cpu_mpi" not in q.calls and "solve_cpu_mpi" not in q.calls


def test_cancel_rejects_job_change_before_release(client, tmp_path, monkeypatch):
    engine, q, _ = client
    _study_scope(engine, q, monkeypatch, "pcss_per_compute")
    q.worker.update(status="PENDING", allocated_hosts=[], control_host=None)
    original = q.send
    n = 0
    def send(body):
        nonlocal n
        answer = original(body)
        if body["operation"] == "status_cpu_mpi":
            n += 1
            if n > 1:
                answer["reservations"][0]["slurm_job_id"] = "54321"
        return answer
    q.send = send
    session = engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease")
    session._study_cancelled = lambda: True
    with pytest.raises(MicroLabPoolError, match="job"):
        session.open(timeout_s=2, poll_interval_s=.01)
    assert "release_cpu_mpi" not in q.calls


def test_expired_after_last_solve_can_release_without_running_placement(client, tmp_path, monkeypatch):
    engine, q, _ = client
    _study_scope(engine, q, monkeypatch, "pcss_per_compute")
    session = engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease")
    session.open(timeout_s=2, poll_interval_s=.01)
    session.compute(problem("fdm"), engine="fdm", steps=40, result="summary",
                    checkpoint=tmp_path / "solve", timeout_s=2, poll_interval_s=.01)
    q.worker.update(status="TIMEOUT", allocated_hosts=[], control_host=None)
    engine._status_only_mpi_bridge = True
    reopened = engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease")
    reopened._study_solve_root = tmp_path / "solve"
    reopened.open(timeout_s=2, poll_interval_s=.01, reconcile=True)
    reopened.release(timeout_s=2, poll_interval_s=.01, reconcile=True)
    assert reopened.released
    assert q.calls.count("reserve_cpu_mpi") == q.calls.count("solve_cpu_mpi") == 1
    assert "release_cpu_mpi" not in q.calls


@pytest.mark.parametrize("corruption", ["none", "wrong_root", "missing_record", "wrong_owner", "submission", "result"])
def test_cancel_unsubmitted_slot_requires_exact_pinned_request(client, tmp_path, monkeypatch, corruption):
    from fullmag.live.remote_engine_mpi import _Checkpoint
    from uuid import uuid4
    engine, q, _ = client
    _study_scope(engine, q, monkeypatch, "pcss_per_compute")
    session = engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease")
    session.open(timeout_s=2, poll_interval_s=.01)
    solve = _Checkpoint(tmp_path / "solve")
    model = {"schema": "fullmag.cpu_mpi.box.v1"}
    if corruption != "missing_record":
        record = dict(model=model, request_id=session.request["request_id"], owner=session.request["owner"],
                      solve_id=str(uuid4()))
        if corruption == "wrong_owner":
            record["owner"] = {}
        solve.claim("solve-request.json", record)
    if corruption in ("submission", "result"):
        solve.claim("submission.json" if corruption == "submission" else "result.json", {})
    session.ledger.claim("active-0.json", {"checkpoint": str(solve.path)})
    session._study_cancelled = lambda: True
    session._study_solve_root = tmp_path / ("wrong" if corruption == "wrong_root" else "solve")
    engine._status_only_mpi_bridge = True
    reopened = engine.mpi_reservation(mode="pcss_per_compute", checkpoint=tmp_path / "lease")
    reopened._study_cancelled = session._study_cancelled
    reopened._study_solve_root = session._study_solve_root
    if corruption == "none":
        reopened.open(timeout_s=2, poll_interval_s=.01, reconcile=True)
        assert reopened.cancelled and reopened.released
        assert q.calls.count("release_cpu_mpi") == 1
    else:
        with pytest.raises(MicroLabPoolError):
            reopened.open(timeout_s=2, poll_interval_s=.01, reconcile=True)
        assert "release_cpu_mpi" not in q.calls
    assert q.calls.count("reserve_cpu_mpi") == 1
    assert "solve_cpu_mpi" not in q.calls
