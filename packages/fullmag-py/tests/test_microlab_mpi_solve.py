"""CPU MPI solve uses a bounded canonical Problem and binds every reply to its attempt."""
from dataclasses import replace
from types import SimpleNamespace

import pytest
import fullmag as fm
from fullmag.client._transport import HttpTransport
from fullmag.live.microlab_mpi_solve import _lower
from fullmag.live.microlab_pool import MicroLabPoolError, SESSION_HEADER

REQUEST = "9ed25cb0-eda3-45a1-88c9-eab60fa246b7"
SOLVE = "190b68ad-9a58-4e8d-a47c-6eaa9b96fb74"
WORKER = {"task_id": 17, "attempt_id": "attempt_1", "slurm_job_id": "1234", "status": "RUNNING",
          "control_host": "node02", "allocated_hosts": ["node01", "node02"]}
OPTIONS = dict(local_api_url="http://localhost:8081", session_handle="session")


def problem(engine, direction=(1, 0, 0), *, size=(40e-9, 20e-9, 10e-9)):
    return fm.Problem(
        name="box", magnets=[fm.Ferromagnet(name="body", geometry=fm.Box(size=size, name="body"),
            material=fm.Material(name="Py", Ms=800e3, A=13e-12, alpha=.5), m0=fm.texture.uniform(*direction))],
        energy=[fm.Exchange(), fm.Zeeman(B=(0, 0, .001)),
                fm.Demag() if engine == "fdm" else fm.Demag(model="airbox", variant="dirichlet")],
        study=fm.TimeEvolution(dynamics=fm.LLG(fixed_timestep=1e-13, integrator="rk4"), outputs=[]),
        discretization=fm.DiscretizationHints(**({"fdm": fm.FDM(cell=(5e-9,)*3)} if engine == "fdm" else
                                                 {"fem": fm.FEM(order=1, maximum_element_size=5e-9)})))


def response(body):
    return {k: body[k] for k in ("operation", "request_id", "task_id", "expected_attempt_id", "expected_slurm_job_id", "solve_id")} | {
        "engine": "fdm", "state": "succeeded", "nodes": 2, "ranks": 4,
        "summary": {"steps": 10, "time_s": 1e-12, "solve_seconds": .3, "peak_rss_kib": 12345,
                    "energy_j": -1e-20, "mean_m": [1., 0., 0.], "max_unit_error": 1e-15}}


@pytest.mark.parametrize("engine", ["fdm", "fem"])
def test_problem_solve_and_status(monkeypatch, engine):
    calls = []
    def request(self, method, path, *, headers, json_body):
        calls.append(json_body)
        assert (method, path, headers) == ("POST", "/v2/platform/microlab/queue", {SESSION_HEADER: "session"})
        r = response(json_body); r["engine"] = engine
        if json_body["operation"] == "status_cpu_mpi_solve":
            r.update(state="running", summary=None)
        return SimpleNamespace(json=lambda: r)
    monkeypatch.setattr(HttpTransport, "request", request)
    p = problem(engine)
    result = fm.solve_microlab_cpu_mpi(REQUEST, reservation=WORKER, solve_id=SOLVE, problem=p,
                                      engine=engine, steps=10, **OPTIONS)
    assert result["state"] == "succeeded" and result["engine"] == engine
    model = calls[0]["model"]
    assert model["cells"] == [8, 4, 2] and model["spacing_m"] == [5e-9]*3
    assert model["field_a_m"][2] == pytest.approx(.001 / (4e-7*__import__("math").pi))
    assert model["demag"] is True
    status = fm.microlab_cpu_mpi_solve_status(REQUEST, reservation=WORKER, solve_id=SOLVE, **OPTIONS)
    assert status["state"] == "running" and "model" not in calls[1]
    assert calls[1] == {k:v for k,v in calls[0].items() if k != "model"} | {"operation":"status_cpu_mpi_solve"}


def test_unsupported_problem_fails_before_network(monkeypatch):
    monkeypatch.setattr(HttpTransport, "request", lambda *_a, **_kw: pytest.fail("unexpected network"))
    p = problem("fdm")
    invalid = [replace(p, energy=[fm.Exchange(), fm.Demag(model="airbox", variant="robin")]),
               replace(p, energy=[fm.Exchange(), fm.UniaxialAnisotropy(1000.)]),
               replace(p, runtime=fm.RuntimeSelection(device_target="gpu")),
               replace(p, discretization=fm.DiscretizationHints(fdm=fm.FDM(cell=(3e-9,)*3))),
               replace(p, study=fm.TimeEvolution(dynamics=fm.LLG(fixed_timestep=1e-13, integrator="heun"), outputs=[]))]
    for value in invalid:
        with pytest.raises(ValueError):
            fm.solve_microlab_cpu_mpi(REQUEST, reservation=WORKER, solve_id=SOLVE, problem=value,
                                      engine="fdm", steps=10, **OPTIONS)
    with pytest.raises(ValueError):
        _lower(p, "fdm", True)
    with pytest.raises(ValueError):
        fm.microlab_cpu_mpi_solve_status(REQUEST, reservation={**WORKER, "slurm_job_id": None}, solve_id=SOLVE, **OPTIONS)


@pytest.mark.parametrize("change", [
    {"solve_id":"wrong"}, {"expected_attempt_id":"other"}, {"expected_slurm_job_id":"1235"},
    {"engine":"fem"}, {"state":"running"}, {"nodes":1}, {"ranks":3},
    {"summary":{"steps":9, "time_s":9e-13, "solve_seconds":1., "peak_rss_kib":10,
                "energy_j":0., "mean_m":[1.,0.,0.], "max_unit_error":0.}},
])
def test_reject_incompatible_reply_without_retry(monkeypatch, change):
    calls = []
    def request(self, method, path, *, headers, json_body):
        calls.append(json_body)
        return SimpleNamespace(json=lambda: response(json_body) | change)
    monkeypatch.setattr(HttpTransport, "request", request)
    with pytest.raises(MicroLabPoolError):
        fm.solve_microlab_cpu_mpi(REQUEST, reservation=WORKER, solve_id=SOLVE, problem=problem("fdm"),
                                  engine="fdm", steps=10, **OPTIONS)
    assert len(calls) == 1


def confirmed_snapshot():
    import hashlib
    import json
    allocation = {"schema": "fullmag.microlab.cpu_mpi.v1", "nodes": 2, "ranks_per_node": 2,
                  "threads_per_rank": 8, "memory_mib_per_node": 65536, "fabric": "infiniband_required"}
    digest = hashlib.sha256(json.dumps(allocation, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    return dict(operation="status_cpu_mpi", request_id=REQUEST, duration_minutes=10,
                spec=dict(mode="pcss_runner", project_id=None, partition="standard",
                          max_workers=1, num_gpus=0, allocation=allocation),
                allocation_sha256=digest, reservations=[WORKER.copy()], can_submit=False)


@pytest.mark.parametrize("engine, cells, confirmed", [
    ("fdm", (3, 1, 4), True),  # Z is local. Four ranks cannot own nonempty X/Y tiles.
    ("fem", (3, 1, 1), True),
    ("fdm", (1, 1, 4), False),  # Not even one rank per host fits.
    ("fem", (1, 1, 1), False),
])
def test_solve_rejects_empty_partitions_before_submit(monkeypatch, engine, cells, confirmed):
    def unexpected(*args, **kwargs):
        pytest.fail("The invalid partition reached the queue")

    monkeypatch.setattr(HttpTransport, "request", unexpected)
    box = problem(engine, size=tuple(n * 5e-9 for n in cells))
    with pytest.raises(ValueError, match="partition"):
        fm.solve_microlab_cpu_mpi(
            REQUEST, reservation=WORKER, solve_id=SOLVE, problem=box, engine=engine,
            confirmed_reservation=confirmed_snapshot() if confirmed else None, steps=10, **OPTIONS)


def test_status_after_release_uses_saved_confirmed_topology(monkeypatch):
    snapshot = confirmed_snapshot()
    released = {**WORKER, "status": "COMPLETED", "control_host": None, "allocated_hosts": []}
    calls = []

    def request(self, method, path, *, headers, json_body):
        calls.append(json_body)
        return SimpleNamespace(json=lambda: response(json_body))

    monkeypatch.setattr(HttpTransport, "request", request)
    result = fm.microlab_cpu_mpi_solve_status(
        REQUEST, reservation=released, confirmed_reservation=snapshot, solve_id=SOLVE, **OPTIONS)
    assert result["state"] == "succeeded"
    assert calls == [dict(operation="status_cpu_mpi_solve", request_id=REQUEST, task_id=17,
                          expected_attempt_id="attempt_1", expected_slurm_job_id="1234", solve_id=SOLVE)]
    # A saved active worker is also sufficient when paired with its full response.
    fm.microlab_cpu_mpi_solve_status(
        REQUEST, reservation=WORKER, confirmed_reservation=snapshot, solve_id=SOLVE, **OPTIONS)
    with pytest.raises(ValueError):
        fm.microlab_cpu_mpi_solve_status(REQUEST, reservation=released, solve_id=SOLVE, **OPTIONS)
    with pytest.raises(ValueError):
        fm.solve_microlab_cpu_mpi(REQUEST, reservation=released, confirmed_reservation=snapshot,
                                 solve_id=SOLVE, problem=problem("fdm"), engine="fdm", steps=10, **OPTIONS)
    assert len(calls) == 2


@pytest.mark.parametrize("change", ["request", "attempt", "job", "task", "hash", "no_hosts", "not_running", "spec"])
def test_status_rejects_unconfirmed_or_mismatched_snapshot_before_network(monkeypatch, change):
    from copy import deepcopy
    snapshot = deepcopy(confirmed_snapshot())
    worker = {**WORKER, "status": "COMPLETED", "control_host": None, "allocated_hosts": []}
    if change == "request":
        snapshot["request_id"] = "190b68ad-9a58-4e8d-a47c-6eaa9b96fb74"
    elif change == "attempt":
        worker["attempt_id"] = "other"
    elif change == "job":
        worker["slurm_job_id"] = "1235"
    elif change == "task":
        worker["task_id"] = 18
    elif change == "hash":
        snapshot["allocation_sha256"] = "0" * 64
    elif change == "no_hosts":
        snapshot["reservations"][0].update(control_host=None, allocated_hosts=[])
    elif change == "not_running":
        snapshot["reservations"][0]["status"] = "COMPLETED"
    else:
        snapshot["spec"]["allocation"]["ranks_per_node"] = 3
    monkeypatch.setattr(HttpTransport, "request", lambda *_a, **_kw: pytest.fail("unexpected network"))
    with pytest.raises(ValueError):
        fm.microlab_cpu_mpi_solve_status(
            REQUEST, reservation=worker, confirmed_reservation=snapshot, solve_id=SOLVE, **OPTIONS)


def test_status_and_submit_reject_rank_count_inconsistent_with_saved_spec(monkeypatch):
    calls = []

    def request(self, method, path, *, headers, json_body):
        calls.append(json_body)
        return SimpleNamespace(json=lambda: response(json_body) | {"ranks": 2})

    monkeypatch.setattr(HttpTransport, "request", request)
    snapshot = confirmed_snapshot()
    with pytest.raises(MicroLabPoolError):
        fm.microlab_cpu_mpi_solve_status(
            REQUEST, reservation=WORKER, confirmed_reservation=snapshot, solve_id=SOLVE, **OPTIONS)
    with pytest.raises(MicroLabPoolError):
        fm.solve_microlab_cpu_mpi(REQUEST, reservation=WORKER, confirmed_reservation=snapshot,
                                 solve_id=SOLVE, problem=problem("fdm"), engine="fdm", steps=10, **OPTIONS)
    assert len(calls) == 2


@pytest.mark.parametrize("engine", ["fdm", "fem"])
def test_export_is_canonical_model_only_without_network(monkeypatch, engine):
    import json
    monkeypatch.setattr(HttpTransport, "request", lambda *_a, **_kw: pytest.fail("unexpected network"))
    p = problem(engine)
    exported = fm.export_microlab_cpu_mpi_problem(p, engine=engine, steps=10)
    model = json.loads(exported)
    assert model == _lower(p, engine, 10)
    assert exported == json.dumps(model, sort_keys=True, separators=(",", ":"), allow_nan=False)
    assert not ({"request_id", "task_id", "solve_id", "command", "path"} & set(model))


@pytest.mark.parametrize("engine", ["fdm", "fem"])
def test_export_uses_uniform_preset_direction(engine):
    assert _lower(problem(engine, (3, 4, 0)), engine, 10)["m0"] == pytest.approx([0.6, 0.8, 0])
    with pytest.raises(ValueError):
        _lower(problem(engine, (0, 0, 0)), engine, 10)


@pytest.mark.parametrize("runtime", [
    fm.RuntimeSelection(cpu_threads=1),
    fm.RuntimeSelection(parallel_execution=fm.ParallelExecutionPolicy(max_workers=2)),
])
def test_export_rejects_runtime_overrides_outside_the_allocation(runtime):
    with pytest.raises(ValueError, match="reservation"):
        _lower(replace(problem("fdm"), runtime=runtime), "fdm", 10)


@pytest.mark.parametrize("invalid", [True, 1.0])
def test_solve_receipt_requires_integer_task_id(monkeypatch, invalid):
    def request(self, method, path, *, headers, json_body):
        return SimpleNamespace(json=lambda: response(json_body) | {"task_id": invalid})

    monkeypatch.setattr(HttpTransport, "request", request)
    with pytest.raises(MicroLabPoolError):
        fm.microlab_cpu_mpi_solve_status(REQUEST, reservation={**WORKER, "task_id": 1}, solve_id=SOLVE, **OPTIONS)


def test_export_rejects_unsupported_inputs(monkeypatch):
    monkeypatch.setattr(HttpTransport, "request", lambda *_a, **_kw: pytest.fail("unexpected network"))
    p = problem("fdm")
    for value, engine, steps in (
        (p, "fdm", True),
        (p, "fdm", 0),
        (p, "gpu", 10),
        (replace(p, runtime=fm.RuntimeSelection(device_target="gpu")), "fdm", 10),
        (replace(p, energy=[fm.Exchange(), fm.UniaxialAnisotropy(1000.)]), "fdm", 10),
    ):
        with pytest.raises(ValueError):
            fm.export_microlab_cpu_mpi_problem(value, engine=engine, steps=steps)
    with pytest.raises(TypeError):
        fm.export_microlab_cpu_mpi_problem(object(), engine="fdm", steps=10)


@pytest.mark.parametrize("engine", ["fdm", "fem"])
@pytest.mark.parametrize("nodes", [1, 5, 10, 15])
def test_solve_and_status_match_confirmed_one_rank_per_node(monkeypatch, engine, nodes):
    import hashlib
    import json
    from copy import deepcopy

    snapshot = confirmed_snapshot()
    allocation = snapshot["spec"]["allocation"]
    allocation.update(nodes=nodes, ranks_per_node=1)
    snapshot["allocation_sha256"] = hashlib.sha256(
        json.dumps(allocation, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    hosts = [f"node{i:02}" for i in range(1, nodes + 1)]
    worker = {**WORKER, "control_host": hosts[0], "allocated_hosts": hosts}
    snapshot["reservations"] = [worker]
    calls = []
    incorrect_ranks = False

    def request(self, method, path, *, headers, json_body):
        calls.append(json_body)
        reply = response(json_body) | dict(engine=engine, nodes=nodes,
                                           ranks=nodes * 2 if incorrect_ranks else nodes)
        return SimpleNamespace(json=lambda: reply)

    monkeypatch.setattr(HttpTransport, "request", request)
    result = fm.solve_microlab_cpu_mpi(
        REQUEST, reservation=worker, confirmed_reservation=snapshot, solve_id=SOLVE,
        problem=problem(engine), engine=engine, steps=10, **OPTIONS)
    assert (result["nodes"], result["ranks"]) == (nodes, nodes)
    released = {**worker, "status": "COMPLETED", "control_host": None, "allocated_hosts": []}
    status = fm.microlab_cpu_mpi_solve_status(
        REQUEST, reservation=released, confirmed_reservation=snapshot, solve_id=SOLVE, **OPTIONS)
    assert (status["nodes"], status["ranks"]) == (nodes, nodes)
    incorrect_ranks = True
    with pytest.raises(MicroLabPoolError):
        fm.microlab_cpu_mpi_solve_status(
            REQUEST, reservation=released, confirmed_reservation=snapshot, solve_id=SOLVE, **OPTIONS)
    assert [c["operation"] for c in calls] == [
        "solve_cpu_mpi", "status_cpu_mpi_solve", "status_cpu_mpi_solve"]
    assert calls[0]["model"]["engine"] == engine
    assert "model" not in calls[1]

    # A reservation cannot silently change its placement after confirmation.
    changed = deepcopy(worker)
    changed["allocated_hosts"][-1] = "other-node"
    with pytest.raises(ValueError):
        fm.microlab_cpu_mpi_solve_status(
            REQUEST, reservation=changed, confirmed_reservation=snapshot, solve_id=SOLVE, **OPTIONS)
    assert len(calls) == 3


@pytest.mark.parametrize("options", [
    {"magnetization_order": 2},
    {"magnetization_order": 2, "p2_formulation": "bernstein_lumped"},
    {"geometry_order": "quadratic"},
    {"geometry_order": "auto"},
])
def test_unsupported_fem_orders_rejected_before_ir_or_network(monkeypatch, options):
    p = problem("fem")
    p = replace(p, discretization=fm.DiscretizationHints(fem=fm.FEM(order=1, hmax=5e-9, **options)))
    monkeypatch.setattr(type(p), "to_ir", lambda *_a, **_kw: pytest.fail("No mesh import or IR"))
    monkeypatch.setattr(HttpTransport, "request", lambda *_a, **_kw: pytest.fail("No queue request"))
    with pytest.raises(ValueError, match="P1 magnetization"):
        fm.solve_microlab_cpu_mpi(REQUEST, reservation=WORKER, solve_id=SOLVE, problem=p,
                                  engine="fem", steps=1, **OPTIONS)


def test_manual_fem_airbox_uses_spatial_v2_for_a_box(monkeypatch):
    from fullmag.live import microlab_mpi_fem
    p = problem("fem")
    p = replace(p, runtime_metadata={"study_universe": {
        "mode": "manual", "size": [80e-9, 40e-9, 20e-9],
        "center": [0., 0., 0.], "padding": [0., 0., 0.],
    }})
    calls = []
    def materialize(problem, ir, *, demag):
        calls.append((problem, demag))
        return dict(cells=[0, 0, 0], spacing_m=[0., 0., 0.], nvertices=4, ntets=1), b"mesh"
    monkeypatch.setattr(microlab_mpi_fem, "spatial_fem", materialize)
    model = _lower(p, "fem", 1)
    assert model["schema"] == "fullmag.cpu_mpi.model.v2"
    assert model["demag"] and calls == [(p, True)]
