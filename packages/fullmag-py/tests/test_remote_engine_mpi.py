"""On-demand CPU MPI through the authenticated Remote Engine queue."""
import base64
from dataclasses import replace
import hashlib
import json
import math
from types import SimpleNamespace

import pytest

from live_api_fake import FakeFullmagApi

import fullmag as fm
from fullmag.client._transport import HttpTransport
from fullmag.client.errors import ApiError, FullmagConnectionError
from fullmag.live.microlab_pool import MicroLabPoolError, SESSION_HEADER


def problem(engine):
    return fm.Problem(
        name="film", magnets=[fm.Ferromagnet(name="body",
            geometry=fm.Box(name="body", size=(288e-9, 192e-9, 24e-9)),
            material=fm.Material(name="Py", Ms=800e3, A=13e-12, alpha=.02),
            m0=fm.texture.uniform(1, 0, 0))],
        energy=[fm.Exchange(), fm.Zeeman(B=tuple(4e-7*math.pi*h for h in (0., 40000., 12000.))),
                fm.Demag() if engine == "fdm" else fm.Demag(model="airbox", variant="dirichlet")],
        study=fm.TimeEvolution(dynamics=fm.LLG(fixed_timestep=2e-14, integrator="rk4",
                                               gamma=221100.), outputs=[]),
        discretization=fm.DiscretizationHints(**({"fdm": fm.FDM(cell=(6e-9,)*3)} if engine == "fdm" else
                                                 {"fem": fm.FEM(order=1, maximum_element_size=6e-9)})))


class Queue:
    def __init__(self):
        self.calls = []
        self.limit = 5
        self.enabled = True
        self.v2_enabled = False
        self.chunks = {}
        self.lost = None
        self.offline = None
        self.username = "test-user"
        self.change = None
        self.modify = lambda op, reply: None
        self.worker = dict(task_id=17, attempt_id="trial", slurm_job_id="12345",
                           allocated_hosts=[f"n{i}" for i in range(5)], control_host="n0", status="RUNNING")

    def send(self, body):
        op = body["operation"]
        self.calls.append(op)
        if self.offline == op:
            self.offline = None
            self.unsent = body
            raise TimeoutError("interrupted before sending")
        if op == "status_cpu_mpi" and not hasattr(self, "rid"):
            raise ApiError(404, "microlab_mpi_reservation_not_found", "Missing")
        if op == "status_cpu_mpi_solve" and not hasattr(self, "solve"):
            raise ApiError(502, "microlab_queue_error", "No confirmed result")
        if op == "catalog":
            return dict(operation=op, enabled=True, projects=[dict(id=31)], partitions=["standard"],
                        cpu_mpi_box_solve_enabled=self.enabled, cpu_mpi_max_nodes=self.limit,
                        cpu_mpi_model_v2_enabled=self.v2_enabled)
        if op == "plan_cpu_mpi":
            self.spec = {k: v for k, v in body.items() if k != "operation"}
            self.sha = hashlib.sha256(json.dumps(body["allocation"], separators=(",", ":"), sort_keys=True).encode()).hexdigest()
            return dict(operation=op, **{k: v for k, v in self.spec.items() if k != "num_gpus"},
                        can_submit=False, reasons=["MPI_RUNTIME_UNQUALIFIED"], allocation_sha256=self.sha,
                        budget=dict(ranks=5, solver_cpus=30, allocated_cpus=50, allocated_cpus_per_node=10,
                                    memory_mib=122880, slurm_cpus_per_task=10, concurrent_nodes=5))
        if op == "reserve_cpu_mpi":
            assert body["spec"] == self.spec and body["duration_minutes"] in (10, 30)
            self.duration = body["duration_minutes"]
            self.rid = body["request_id"]
        assert body["request_id"] == self.rid
        if op == "stage_cpu_mpi_model":
            chunk = base64.b64decode(body["data_b64"], validate=True)
            key = body["solve_id"], body["payload_sha256"], body["offset"]
            assert self.chunks.setdefault(key, chunk) == chunk
            if self.lost == op:
                self.lost = None
                raise TimeoutError(op)
            return {k: v for k, v in body.items() if k != "data_b64"} | {"accepted_bytes": len(chunk)}
        if op == "solve_cpu_mpi":
            if body["model"]["schema"] == "fullmag.cpu_mpi.model.v2":
                model = body["model"]
                chunks = [self.chunks[body["solve_id"], model["payload_sha256"], offset]
                          for offset in range(0, model["payload_bytes"], 45000)]
                payload = b"".join(chunks)
                assert len(payload) == model["payload_bytes"]
                assert hashlib.sha256(payload).hexdigest() == model["payload_sha256"]
            self.solve = body
        if op == "release_cpu_mpi":
            self.worker.update(status="CANCELLED", allocated_hosts=[], control_host=None)
        if self.lost == op:
            self.lost = None
            raise TimeoutError(op)
        if op in ("reserve_cpu_mpi", "status_cpu_mpi", "release_cpu_mpi"):
            task = dict(self.worker)
            if op == "reserve_cpu_mpi":
                task.update(status="PENDING", allocated_hosts=[], control_host=None, slurm_job_id=None)
            if op == "release_cpu_mpi":
                assert body["expected_attempt_id"] == "trial" and body["expected_slurm_job_id"] == "12345"
                task.update(status="CANCELLED", allocated_hosts=[], control_host=None)
            if op == "status_cpu_mpi" and self.change:
                task.update(self.change)
            return dict(operation=op, request_id=self.rid, spec=self.spec, duration_minutes=self.duration,
                        reservations=[task], allocation_sha256=self.sha, can_submit=False)
        assert op in ("solve_cpu_mpi", "status_cpu_mpi_solve")
        assert body["solve_id"] == self.solve["solve_id"]
        result = {k: v for k, v in body.items() if k != "model"}
        summary = None if op == "solve_cpu_mpi" else dict(steps=40, time_s=8e-13, solve_seconds=17.,
            peak_rss_kib=12000, energy_j=1e-18, mean_m=[1., 0., 0.], max_unit_error=1e-15)
        return dict(**result, engine=self.solve["model"]["engine"], nodes=5, ranks=5,
                    state="succeeded" if summary else "running", summary=summary)


def remote(url):
    return fm.remote_engine(
        routing=fm.StageRoutingPolicy(default="pcss_per_compute"),
        device="cpu", num_cpus=6, memory_gb=24, per_compute_time_limit="00:10:00",
        cpu_mpi=dict(nodes=5, ranks_per_node=1, fabric="infiniband_required"),
        project_id=31, local_api_url=url, session_handle="local-handle",
    )


@pytest.fixture
def client(monkeypatch, tmp_path):
    queue = Queue()

    def request(self, method, path, *, headers, json_body=None):
        assert headers == {SESSION_HEADER: "local-handle"}
        if path.endswith("/policy"):
            queue.policy = json_body
            return SimpleNamespace(json=lambda: {"policy": json_body})
        if method == "GET" and path.endswith("/state"):
            return SimpleNamespace(json=lambda: {"policy": queue.policy,
                "auth_preflight": {"signed_in": True, "username": queue.username}})
        assert (method, path) == ("POST", "/v2/platform/microlab/queue")
        result = queue.send(json_body)
        queue.modify(json_body["operation"], result)
        return SimpleNamespace(json=lambda: result)

    monkeypatch.setattr(HttpTransport, "request", request)
    with remote("http://localhost:3283") as engine:
        yield engine, queue, tmp_path / "run"


def compute(client, lane="fem", steps=40, **kwargs):
    engine, _, folder = client
    return engine.compute(problem(lane), engine=lane, steps=steps, result="summary",
                          checkpoint=folder, poll_interval_s=.01, timeout_s=2, **kwargs)


@pytest.mark.parametrize("lane", ["fem", "fdm"])
def test_remote_solver_one_allocation_one_solve_and_replay(client, lane):
    _, queue, folder = client
    result = compute(client, lane)
    assert result["summary"]["solve_seconds"] == 17.
    assert queue.spec["mode"] == "pcss_per_compute"
    assert queue.solve["model"]["cells"] == [48, 32, 4]
    assert queue.solve["model"]["engine"] == lane
    assert queue.solve["model"]["field_a_m"] == pytest.approx([0., 40000., 12000.])
    assert queue.solve["model"]["gamma0_m_a_s"] == 221100.
    assert queue.calls == ["catalog", "plan_cpu_mpi", "reserve_cpu_mpi", "status_cpu_mpi",
                           "solve_cpu_mpi", "status_cpu_mpi_solve", "status_cpu_mpi", "release_cpu_mpi"]
    assert compute(client, lane) == result
    assert queue.calls.count("reserve_cpu_mpi") == queue.calls.count("solve_cpu_mpi") == 1
    assert all(b"local-handle" not in p.read_bytes() for p in folder.iterdir() if p.is_file())


@pytest.mark.parametrize("op", ["reserve_cpu_mpi", "solve_cpu_mpi"])
def test_resume_unknown_request_by_identity(client, op):
    _, queue, _ = client
    queue.lost = op
    with pytest.raises(TimeoutError):
        compute(client)
    assert "release_cpu_mpi" not in queue.calls
    with pytest.raises(MicroLabPoolError):
        compute(client, steps=41)
    assert compute(client)["state"] == "succeeded"
    assert queue.calls.count(op) == 1


@pytest.mark.parametrize("change", [{"attempt_id": "different"}, {"task_id": 45},
                                      {"allocated_hosts": ["n0"] * 5}])
def test_changed_worker_never_runs(client, change):
    _, queue, _ = client
    queue.change = change
    with pytest.raises(MicroLabPoolError):
        compute(client)
    assert "solve_cpu_mpi" not in queue.calls
    assert "release_cpu_mpi" not in queue.calls


@pytest.mark.parametrize("enabled,limit", [(False, 5), (True, 0), (True, 4)])
def test_no_reservation_without_gateway_and_quota(client, enabled, limit):
    _, queue, _ = client
    queue.enabled, queue.limit = enabled, limit
    with pytest.raises(MicroLabPoolError):
        compute(client)
    assert queue.calls == ["catalog"]


def test_policy_drift_and_invalid_steps_rejected_before_network(client):
    engine, queue, _ = client
    with pytest.raises(ValueError):
        compute(client, steps=0)
    engine.project_id = 32
    with pytest.raises(MicroLabPoolError):
        compute(client)
    assert not queue.calls


def test_lost_release_only_polls_original_allocation(client):
    _, queue, _ = client
    queue.lost = "release_cpu_mpi"
    with pytest.raises(TimeoutError):
        compute(client)
    assert compute(client)["state"] == "succeeded"
    assert queue.calls[-1] == "status_cpu_mpi"
    for op in ("reserve_cpu_mpi", "solve_cpu_mpi", "release_cpu_mpi"):
        assert queue.calls.count(op) == 1


def test_no_mutations_from_a_partial_checkpoint(client):
    _, queue, folder = client
    folder.mkdir(mode=0o700)
    (folder / "submission.json").write_text("{}")
    with pytest.raises(MicroLabPoolError):
        compute(client)
    assert not queue.calls


@pytest.mark.parametrize("change", ["engine", "duration", "steps", "rank"])
def test_bad_result_never_releases_an_unconfirmed_solve(client, change):
    _, queue, _ = client

    def alter(op, data):
        if op == "status_cpu_mpi_solve":
            if change == "duration":
                data["summary"]["time_s"] *= 2
            elif change == "steps":
                data["summary"]["steps"] += 1
            elif change == "engine":
                data["engine"] = "fdm"
            else:
                data["ranks"] += 1

    queue.modify = alter
    with pytest.raises(MicroLabPoolError):
        compute(client)
    assert "release_cpu_mpi" not in queue.calls


def test_cannot_release_from_a_locally_fabricated_result(client):
    _, queue, folder = client
    queue.lost = "solve_cpu_mpi"
    with pytest.raises(TimeoutError):
        compute(client)
    forged = dict(json.loads((folder / "submission.json").read_text()), state="failed",
                  engine="fem", nodes=5, ranks=5, operation="status_cpu_mpi_solve", summary=None)
    (folder / "result.json").write_text(json.dumps(forged))
    with pytest.raises(MicroLabPoolError):
        compute(client)
    assert "release_cpu_mpi" not in queue.calls


def test_bad_plan_cannot_allocate(client):
    _, queue, _ = client
    queue.modify = lambda op, data: data.update(allocation_sha256="0"*64) if op == "plan_cpu_mpi" else None
    with pytest.raises(MicroLabPoolError):
        compute(client)
    assert queue.calls == ["catalog", "plan_cpu_mpi"]


def test_no_silent_reduction_to_summary(client):
    engine, queue, folder = client
    with pytest.raises(ValueError):
        engine.compute(problem("fem"), engine="fem", steps=40, result="zarr", checkpoint=folder)
    assert not queue.calls and not folder.exists()


def test_wrong_run_route_is_rejected(client):
    engine, queue, _ = client
    engine.routing = fm.StageRoutingPolicy(default="local")
    with pytest.raises(MicroLabPoolError, match="on-demand"):
        compute(client)
    assert not queue.calls


def test_timeout_during_placement_can_resume_without_resubmitting(client, monkeypatch):
    from fullmag.live import remote_engine_mpi

    engine, queue, folder = client
    now = 0.0

    def sleep(delay):
        nonlocal now
        now += delay
        # The allocation becomes available exactly as the caller's wait expires.
        queue.change = None

    monkeypatch.setattr(remote_engine_mpi, "time", SimpleNamespace(monotonic=lambda: now, sleep=sleep))
    queue.change = dict(status="placement_unconfirmed", allocated_hosts=[], control_host=None)
    with pytest.raises(TimeoutError, match="same checkpoint"):
        engine.compute(problem("fem"), engine="fem", steps=40, result="summary", checkpoint=folder,
                       poll_interval_s=.01, timeout_s=.005)
    assert queue.calls.count("status_cpu_mpi") == 1
    assert "solve_cpu_mpi" not in queue.calls
    assert compute(client)["state"] == "succeeded"
    assert queue.calls.count("reserve_cpu_mpi") == 1


def test_missing_gateway_diagnostic_names_the_blocked_operation(client):
    _, queue, _ = client
    queue.enabled, queue.limit = False, 0
    with pytest.raises(MicroLabPoolError, match="Solve gateway"):
        compute(client)
    assert queue.calls == ["catalog"]


@pytest.mark.parametrize("op", ["reserve_cpu_mpi", "solve_cpu_mpi", "release_cpu_mpi"])
@pytest.mark.parametrize("failure", ["disconnect", "bad_gateway"])
def test_lost_http_response_never_replays_a_mutation(tmp_path, op, failure):
    queue = Queue()

    def handle(request):
        body = request.json()
        reply = queue.send(body)
        if body["operation"] == op and queue.calls.count(op) == 1:
            # The server applied the operation before the response was lost.
            return None if failure == "disconnect" else (502, b"Bad Gateway", {})
        return 200, reply, {}

    def policy(request):
        queue.policy = request.json()
        return 200, {"policy": queue.policy}, {}

    def state(_):
        return 200, {"policy": queue.policy, "auth_preflight": {
            "signed_in": True, "username": queue.username}}, {}

    with FakeFullmagApi() as api:
        api.route("PUT", "/v2/platform/microlab/remote-engine/policy", policy)
        api.route("GET", "/v2/platform/microlab/remote-engine/state", state)
        api.route("POST", "/v2/platform/microlab/queue", handle)
        with remote(api.url) as engine:
            run = engine, queue, tmp_path / "run"
            with pytest.raises(FullmagConnectionError if failure == "disconnect" else ApiError):
                compute(run)
            assert queue.calls[-1] == op
            assert compute(run)["state"] == "succeeded"
    for mutation in ("reserve_cpu_mpi", "solve_cpu_mpi", "release_cpu_mpi"):
        assert queue.calls.count(mutation) == 1


@pytest.mark.parametrize("change", [
    {"status": "CANCELLED", "allocated_hosts": [], "control_host": None},
    {"attempt_id": "another"},
    {"slurm_job_id": "987"},
    {"control_host": "n1"},
    {"allocated_hosts": ["n0", "n1", "n2", "n3", "n9"]},
])
def test_resume_before_first_solve_rechecks_live_placement(client, monkeypatch, change):
    from fullmag.live import remote_engine_mpi

    def interrupt(*args, **kwargs):
        raise InterruptedError

    _, queue, folder = client
    with monkeypatch.context() as patch:
        patch.setattr(remote_engine_mpi, "_solve", interrupt)
        with pytest.raises(InterruptedError):
            compute(client)
    assert (folder / "placement.json").exists() and not (folder / "submission.json").exists()
    queue.change = change
    with pytest.raises(MicroLabPoolError):
        compute(client)
    assert queue.calls[-1] == "status_cpu_mpi"
    assert queue.calls.count("reserve_cpu_mpi") == 1
    assert "solve_cpu_mpi" not in queue.calls and "release_cpu_mpi" not in queue.calls
    queue.change = None
    assert compute(client)["state"] == "succeeded"
    assert queue.calls.count("solve_cpu_mpi") == 1


def test_changed_job_while_waiting_does_not_run(client):
    _, queue, _ = client
    def placement(op, reply):
        if op == "status_cpu_mpi" and queue.calls.count(op) == 1:
            reply["reservations"][0].update(status="SUBMITTED", slurm_job_id="12344",
                                             allocated_hosts=[], control_host=None)
    queue.modify = placement
    with pytest.raises(MicroLabPoolError, match="changed"):
        compute(client)
    assert "solve_cpu_mpi" not in queue.calls


@pytest.mark.parametrize("op", ["reserve_cpu_mpi", "solve_cpu_mpi", "release_cpu_mpi"])
def test_reconcile_interruption_before_request(client, op):
    _, queue, folder = client
    queue.offline = op
    with pytest.raises(TimeoutError, match="before sending"):
        compute(client)
    if op != "release_cpu_mpi":
        with pytest.raises(ApiError):
            compute(client)
        assert queue.calls.count(op) == 1
    answer = compute(client, reconcile=True)
    assert answer["state"] == "succeeded"
    request = json.loads((folder / "request.json").read_text())
    assert queue.rid == queue.unsent["request_id"] == request["request_id"]
    assert queue.solve["solve_id"] == request["solve_id"]
    if op == "solve_cpu_mpi":
        assert queue.solve == queue.unsent


def test_explicit_recovery_does_not_send_solve_on_reassigned_hosts(client):
    _, queue, _ = client
    queue.offline = "solve_cpu_mpi"
    with pytest.raises(TimeoutError, match="before sending"):
        compute(client)
    queue.change = {"control_host": "n1"}
    with pytest.raises(MicroLabPoolError, match="placement"):
        compute(client, reconcile=True)
    assert queue.calls.count("solve_cpu_mpi") == 1
    assert "release_cpu_mpi" not in queue.calls
    queue.change = None
    assert compute(client, reconcile=True)["state"] == "succeeded"
    assert queue.solve == queue.unsent


def test_another_tab_changes_policy_during_plan(client):
    _, queue, _ = client
    def change_policy(op, _):
        if op == "plan_cpu_mpi":
            queue.policy = dict(queue.policy, default_target="local")
    queue.modify = change_policy
    with pytest.raises(MicroLabPoolError, match="changed"):
        compute(client)
    assert "reserve_cpu_mpi" not in queue.calls


def test_checkpoint_bound_to_microlab_user(client):
    _, queue, _ = client
    queue.offline = "reserve_cpu_mpi"
    with pytest.raises(TimeoutError):
        compute(client)
    queue.username = "someone-else"
    with pytest.raises(MicroLabPoolError):
        compute(client, reconcile=True)
    assert queue.calls.count("reserve_cpu_mpi") == 1


def test_drift_during_placement_stops_solve_and_keeps_identity(client):
    engine, queue, folder = client
    def update(op, _):
        if op == "status_cpu_mpi":
            queue.policy = dict(queue.policy, default_target="local")
    queue.modify = update
    with pytest.raises(MicroLabPoolError, match="changed"):
        compute(client)
    assert not (folder / "submission.json").exists()
    assert "solve_cpu_mpi" not in queue.calls
    queue.modify = lambda op, reply: None
    engine.sync_policy()
    assert compute(client)["state"] == "succeeded"
    assert queue.calls.count("reserve_cpu_mpi") == 1


def test_reconciliation_does_not_replace_a_missing_confirmed_reservation(client):
    _, queue, _ = client
    queue.offline = "status_cpu_mpi"
    with pytest.raises(TimeoutError):
        compute(client)
    del queue.rid
    with pytest.raises(ApiError):
        compute(client, reconcile=True)
    assert queue.calls.count("reserve_cpu_mpi") == 1


def test_workspace_policy_cannot_be_used_as_an_unscoped_problem(client):
    engine, queue, _ = client
    engine.workspace_project_id = "session-a"
    with pytest.raises(MicroLabPoolError, match="workspace"):
        compute(client)
    assert not queue.calls



def spatial_problem():
    p = problem("fdm")
    magnet = replace(p.magnets[0], geometry=fm.Cylinder(name="body", radius=60e-9, height=24e-9),
                     m0=fm.texture.vortex(core_radius=10e-9))
    return replace(p, magnets=[magnet])


def spatial_compute(engine, folder, **kwargs):
    return engine.compute(spatial_problem(), engine="fdm", steps=40, result="summary",
                          checkpoint=folder, poll_interval_s=.01, timeout_s=2, **kwargs)


@pytest.mark.parametrize("reusable", [False, True])
def test_v2_interrupted_upload_resumes_before_submission(client, tmp_path, reusable):
    engine, q, folder = client
    q.v2_enabled = True
    if reusable:
        session = engine.mpi_reservation(mode="pcss_reserved", checkpoint=tmp_path / "reservation",
                                         duration="30m", model_version=2)
        session.open(timeout_s=2, poll_interval_s=.01)
        run = lambda: session.compute(spatial_problem(), engine="fdm", steps=40, result="summary",
                                      checkpoint=folder, timeout_s=2, poll_interval_s=.01)
    else:
        run = lambda: spatial_compute(engine, folder)
    q.lost = "stage_cpu_mpi_model"
    with pytest.raises(TimeoutError, match="stage_cpu_mpi_model"):
        run()
    assert not (folder / "submission.json").exists()
    assert "solve_cpu_mpi" not in q.calls
    assert q.chunks
    if reusable:
        assert not list((tmp_path / "reservation").glob("active-*.json"))
    assert run()["state"] == "succeeded"
    assert q.solve["model"]["schema"] == "fullmag.cpu_mpi.model.v2"
    assert q.calls.count("solve_cpu_mpi") == 1
    assert q.calls.count("stage_cpu_mpi_model") >= 2
    if reusable:
        session.release(timeout_s=2, poll_interval_s=.01)


def test_v2_unavailable_does_not_reserve_and_v1_session_rejects_v2(client, tmp_path):
    engine, q, folder = client
    with pytest.raises(MicroLabPoolError, match="v2"):
        spatial_compute(engine, folder)
    assert q.calls == ["catalog"]
    q.v2_enabled = True
    session = engine.mpi_reservation(mode="pcss_reserved", checkpoint=tmp_path / "reservation",
                                     duration="30m", model_version=1)
    session.open(timeout_s=2, poll_interval_s=.01)
    with pytest.raises(MicroLabPoolError, match="v1"):
        session.compute(spatial_problem(), engine="fdm", steps=40, result="summary", checkpoint=folder,
                        timeout_s=2, poll_interval_s=.01)
    assert "stage_cpu_mpi_model" not in q.calls and "solve_cpu_mpi" not in q.calls
    session.release(timeout_s=2, poll_interval_s=.01)


def test_invalid_local_solve_checkpoint_never_claims_worker(client, tmp_path):
    engine, q, folder = client
    session = engine.mpi_reservation(mode="pcss_reserved", checkpoint=tmp_path / "reservation", duration="30m")
    session.open(timeout_s=2, poll_interval_s=.01)
    folder.mkdir(mode=0o700)
    (folder / "solve-request.json").write_text(json.dumps({"solve_id": "invalid"}))
    with pytest.raises(MicroLabPoolError, match="checkpoint"):
        session.compute(problem("fdm"), engine="fdm", steps=40, result="summary", checkpoint=folder,
                        timeout_s=2, poll_interval_s=.01)
    assert not list((tmp_path / "reservation").glob("active-*.json"))
    assert "solve_cpu_mpi" not in q.calls
    session.release(timeout_s=2, poll_interval_s=.01)


@pytest.mark.parametrize("reopen", [False, True])
def test_expired_allocation_resumes_original_solve_by_status_only(client, tmp_path, reopen):
    engine, q, folder = client
    q.v2_enabled = True
    kwargs = dict(mode="pcss_reserved", checkpoint=tmp_path / "reservation", duration="30m", model_version=2)
    session = engine.mpi_reservation(**kwargs).open(timeout_s=2, poll_interval_s=.01)
    def run(session):
        return session.compute(spatial_problem(), engine="fdm", steps=40, result="summary", checkpoint=folder,
                               timeout_s=2, poll_interval_s=.01)
    q.lost = "solve_cpu_mpi"
    with pytest.raises(TimeoutError):
        run(session)
    original = dict(q.solve)
    q.change = dict(status="TIMEOUT", allocated_hosts=[], control_host=None)
    if reopen:
        session = engine.mpi_reservation(**kwargs).open(timeout_s=2, poll_interval_s=.01)
    before = len(q.calls)
    assert run(session)["state"] == "succeeded"
    assert q.solve == original
    assert "solve_cpu_mpi" not in q.calls[before:]
    assert "stage_cpu_mpi_model" not in q.calls[before:]
    assert "status_cpu_mpi_solve" in q.calls[before:]
    # A new solve cannot be started on the expired allocation.
    with pytest.raises(MicroLabPoolError):
        session.compute(problem("fdm"), engine="fdm", steps=40, result="summary",
                        checkpoint=tmp_path / "new", timeout_s=2, poll_interval_s=.01)


def test_expired_unknown_solve_cannot_be_replayed(client, tmp_path):
    engine, q, folder = client
    session = engine.mpi_reservation(mode="pcss_reserved", checkpoint=tmp_path / "reservation",
                                     duration="30m").open(timeout_s=2, poll_interval_s=.01)
    args = dict(engine="fdm", steps=40, result="summary", checkpoint=folder, timeout_s=2, poll_interval_s=.01)
    q.offline = "solve_cpu_mpi"
    with pytest.raises(TimeoutError):
        session.compute(problem("fdm"), **args)
    q.change = dict(status="TIMEOUT", allocated_hosts=[], control_host=None)
    reopened = engine.mpi_reservation(mode="pcss_reserved", checkpoint=tmp_path / "reservation",
                                      duration="30m").open(timeout_s=2, poll_interval_s=.01)
    with pytest.raises(MicroLabPoolError, match="placement"):
        reopened.compute(problem("fdm"), reconcile=True, **args)
    assert q.calls.count("solve_cpu_mpi") == 1
    assert "status_cpu_mpi_solve" in q.calls


def test_reopen_rejects_changed_attempt_even_with_pending_solve(client, tmp_path):
    engine, q, folder = client
    kwargs = dict(mode="pcss_reserved", checkpoint=tmp_path / "reservation", duration="30m")
    session = engine.mpi_reservation(**kwargs).open(timeout_s=2, poll_interval_s=.01)
    q.lost = "solve_cpu_mpi"
    with pytest.raises(TimeoutError):
        session.compute(problem("fdm"), engine="fdm", steps=40, result="summary", checkpoint=folder,
                        timeout_s=2, poll_interval_s=.01)
    q.change = dict(status="TIMEOUT", attempt_id="other", allocated_hosts=[], control_host=None)
    with pytest.raises(MicroLabPoolError, match="changed"):
        engine.mpi_reservation(**kwargs).open(timeout_s=2, poll_interval_s=.01)


@pytest.mark.parametrize("reusable", [False, True])
def test_bad_v2_chunk_ack_does_not_claim_submission(client, tmp_path, reusable):
    engine, q, folder = client
    q.v2_enabled = True
    if reusable:
        session = engine.mpi_reservation(mode="pcss_reserved", checkpoint=tmp_path / "reservation",
                                         duration="30m").open(timeout_s=2, poll_interval_s=.01)
        run = lambda: session.compute(spatial_problem(), engine="fdm", steps=40, result="summary",
                                      checkpoint=folder, timeout_s=2, poll_interval_s=.01)
    else:
        run = lambda: spatial_compute(engine, folder)
    def corrupt(op, reply):
        if op == "stage_cpu_mpi_model":
            reply["expected_attempt_id"] = "other"
    q.modify = corrupt
    with pytest.raises(MicroLabPoolError, match="acknowledge"):
        run()
    assert not (folder / "submission.json").exists()
    assert "solve_cpu_mpi" not in q.calls
    q.modify = lambda op, reply: None
    assert run()["state"] == "succeeded"
    if reusable:
        session.release(timeout_s=2, poll_interval_s=.01)


def test_one_shot_expired_allocation_reads_original_solve(client):
    engine, q, folder = client
    q.v2_enabled = True
    q.lost = "solve_cpu_mpi"
    with pytest.raises(TimeoutError):
        spatial_compute(engine, folder)
    original = dict(q.solve)
    q.change = dict(status="TIMEOUT", allocated_hosts=[], control_host=None)
    before = len(q.calls)
    assert spatial_compute(engine, folder, reconcile=True)["state"] == "succeeded"
    assert q.solve == original
    assert "solve_cpu_mpi" not in q.calls[before:]
    assert "stage_cpu_mpi_model" not in q.calls[before:]
    assert "status_cpu_mpi_solve" in q.calls[before:]
    assert "release_cpu_mpi" not in q.calls[before:]


def test_v2_reservation_preflight_fails_before_allocation(client, tmp_path):
    engine, q, _ = client
    with pytest.raises(MicroLabPoolError, match="v2"):
        engine.mpi_reservation(mode="pcss_reserved", checkpoint=tmp_path / "reservation",
                               duration="30m", model_version=2).open(timeout_s=2, poll_interval_s=.01)
    assert q.calls == ["catalog"]


@pytest.mark.parametrize("state", ["DISPATCHING", "CONFIGURING"])
def test_wait_through_dispatch_and_configuration_before_solve(client, state):
    _, queue, _ = client
    queue.change = dict(status=state, allocated_hosts=[], control_host=None,
                        slurm_job_id=None if state == "DISPATCHING" else "12345")

    def finish_dispatch(op, receipt):
        if op == "status_cpu_mpi" and queue.change:
            assert receipt["reservations"][0]["status"] == state
            assert "solve_cpu_mpi" not in queue.calls
            queue.change = None

    queue.modify = finish_dispatch
    assert compute(client)["state"] == "succeeded"
    assert queue.calls.count("reserve_cpu_mpi") == queue.calls.count("solve_cpu_mpi") == 1
    assert queue.calls[3:6] == ["status_cpu_mpi", "status_cpu_mpi", "solve_cpu_mpi"]
