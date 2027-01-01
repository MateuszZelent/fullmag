"""Offline contracts for the authenticated Study to CPU MPI bridge."""
import json
from dataclasses import replace
from pathlib import Path
import numpy as np
import pytest
import fullmag as fm
from fullmag.live import microlab_study_bridge as bridge
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.script_builder import export_builder_draft
from fullmag.runtime.scene_document import build_scene_document_from_builder

SOURCE = """
import fullmag as fm
study = fm.study("bridge-test")
study.engine({backend!r})
study.device("cpu", precision="double")
body = study.geometry(fm.Box(20e-9, 10e-9, 10e-9), name="body", object_id="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.02
body.m = fm.texture.uniform(1, 0, 0)
{grid}
study.solver(integrator="rk4", fix_dt=1e-14)
{stages}
"""

@pytest.fixture
def scene_factory(tmp_path, monkeypatch):
    monkeypatch.setenv("FULLMAG_FEM_MESH_CACHE_DIR", "")
    def make(backend, stages='study.stages.add_run(stage_id="run", until=4e-14)'):
        fm.reset()
        grid = ('study.objects.mesh.defaults(order=1, maximum_element_size=10e-9)'
                if backend == 'fem' else 'study.fdm(default_cell=(5e-9, 5e-9, 5e-9))')
        p = tmp_path / "source.py"
        p.write_text(SOURCE.format(backend=backend, grid=grid, stages=stages))
        loaded = load_problem_from_script(p, lightweight_assets=True)
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        scene["study"]["demag_enabled"] = False
        return scene
    yield make
    fm.reset()

@pytest.mark.parametrize("backend", ["fem", "fdm"])
def test_materialize_run_without_executing_script(scene_factory, tmp_path, backend):
    scene = scene_factory(backend)
    with bridge.prepare(scene, backend, tmp_path) as (problem, steps, model):
        assert steps == 4
        assert model["engine"] == backend
        assert model["schema"] in ("fullmag.cpu_mpi.box.v1", "fullmag.cpu_mpi.model.v2")
        assert problem.runtime.backend_target.value == backend

def test_rejects_multiple_stages_before_any_submission(scene_factory, tmp_path):
    scene = scene_factory("fem", 'study.stages.add_relax(stage_id="relax", max_steps=2, dt=1e-14)\nstudy.stages.add_run(stage_id="run", until=4e-14)')
    with pytest.raises(ValueError, match="stage|Stage|Study"):
        with bridge.prepare(scene, "fem", tmp_path):
            pass

def test_artifacts_are_bound_to_verified_identity(tmp_path):
    model = dict(schema="fullmag.cpu_mpi.model.v2", engine="fdm", steps=2, dt_s=1e-14,
                 payload_bytes=40, payload_sha256="a"*64)
    model = dict(model, payload_sha256=__import__("hashlib").sha256(b"m"*40).hexdigest())
    class Model(dict):
        payload=b"m"*40
    model=Model(model)
    result = dict(state="succeeded", engine="fdm", nodes=1, ranks=1, request_id="r",
                  solve_id="s", task_id=1, expected_attempt_id="a", expected_slurm_job_id="2",
                  summary=dict(steps=2), outputs=dict(ids=np.array([0],dtype=np.uint64),
                  m=np.array([[1.,0.,0.]]),trajectory=np.ones((2,9)),resources=np.ones((1,3)),
                  model=dict(model)))
    receipt=bridge.publish(tmp_path, "12345678-1234-1234-1234-123456789abc", 9, "b"*64,
                           model, result, {"mode":"pcss_per_compute"})
    assert receipt["scene_revision"] == 9
    assert receipt["scene_sha256"] == "b"*64
    assert receipt["files"]["fields.bin"]["size"] == 32
    assert (tmp_path/"mpi"/"model.bin").read_bytes() == b"m"*40
    assert set(receipt["files"]) == {"fields.bin","trajectory.csv","resources.csv","model.bin"}

def test_rejects_nonmatching_policy_and_nonloopback():
    with pytest.raises(ValueError):
        bridge.read_only_client({"pcss_defaults": {}}, "http://example.org", "handle")


@pytest.mark.parametrize("mode", ["pcss_per_compute", "pcss_reserved", "pcss_runner",
                                   "headless", "remote-controlled", "remote", "pool"])
def test_scoped_policy_uses_exact_mode_without_writing_global_state(monkeypatch, mode):
    from fullmag.live.remote_engine import MicroLabRemoteEngine, StageRoutingPolicy
    from fullmag.live.remote_engine_mpi import _intent, _owner
    workspace = "session-0123456789abcdef01234567"
    policy = StageRoutingPolicy(default="pcss_per_compute").to_dict()
    policy["stage_override_session_id"] = workspace
    policy["pcss_defaults"] = dict(project_id=31, partition="standard", requested_device="cpu",
        num_cpus=6, memory_gb=24, cpu_mpi=dict(nodes=5, ranks_per_node=1,
        fabric="infiniband_required", mode=mode), reserved_duration_minutes=240,
        idle_auto_release_minutes=60, pool_max_workers=4, per_compute_time_limit="02:00:00",
        failure_policy="continue_independent", share_reservation_across_projects=True,
        non_blocking_per_compute=True)
    state = {"auth_preflight": {"signed_in": True, "username": "user"},
             "policy": {"other": True}, "session_policies": {workspace: policy}}
    monkeypatch.setattr(MicroLabRemoteEngine, "state", lambda self: state)
    client, selected = bridge.read_only_client(policy, "http://127.0.0.1:3283", "session", workspace)
    try:
        assert selected == mode
        problem = object()
        model = dict(schema="fullmag.cpu_mpi.model.v2", engine="fdm", cells=[8,8,1])
        client._prepared_spatial_mpi = (problem, "fdm", 4, model)
        intent, plan = _intent(client, problem, "fdm", 4, "fields", mode=mode,
                               explicit_session=mode != "pcss_per_compute")
        assert intent["spec"]["mode"] == mode and intent["spec"]["project_id"] == 31
        assert plan["budget"]["ranks"] == 5
        _owner(client, check_policy=True)
        state["session_policies"][workspace] = {"changed": True}
        with pytest.raises(Exception, match="policy changed"):
            _owner(client, check_policy=True)
    finally:
        client.__exit__(None, None, None)

def test_input_manifest_rejects_unpinned_or_linked_files(tmp_path):
    import hashlib
    root = tmp_path / "inputs"
    root.mkdir(mode=0o700)
    path = root / "mesh-0.msh"
    path.write_bytes(b"mesh")
    path.chmod(0o600)
    hashes = {path.name: hashlib.sha256(b"mesh").hexdigest()}
    assert bridge.verify_inputs(root, hashes) == root
    with pytest.raises(ValueError):
        bridge.verify_inputs(root, {path.name: "0" * 64})
    path.unlink()
    path.symlink_to(tmp_path / "elsewhere")
    with pytest.raises(ValueError):
        bridge.verify_inputs(root, hashes)

def test_scene_cannot_override_forced_gpu(scene_factory, tmp_path):
    scene = scene_factory("fdm")
    scene["study"]["requested_device"] = "gpu"
    with pytest.raises(ValueError, match="execution lane"):
        with bridge.prepare(scene, "fdm", tmp_path):
            pass

def test_checkpoint_binding_is_immutable_and_preserves_start(tmp_path):
    p = tmp_path / "binding.json"
    first = bridge._binding(p, "run", "a" * 64)
    assert bridge._binding(p, "run", "a" * 64) == first
    with pytest.raises(ValueError, match="another study"):
        bridge._binding(p, "other", "a" * 64)

def test_cancel_before_submit_does_not_connect(tmp_path, monkeypatch):
    import hashlib
    inputs = tmp_path / "inputs"
    inputs.mkdir(mode=0o700)
    output = tmp_path / "out"
    output.mkdir(mode=0o700)
    (output / "mpi").mkdir(mode=0o700)
    (output / "mpi" / "cancel").touch()
    scene_json = json.dumps({"revision": 1})
    envelope = dict(schema=bridge.SCHEMA, scene_json=scene_json,
        scene_sha256=hashlib.sha256(scene_json.encode()).hexdigest(), policy={},
        local_api_url="http://127.0.0.1:3283", session_handle="unused",
        input_directory=str(inputs), input_sha256={}, output_directory=str(output),
        run_id="12345678-1234-1234-1234-123456789abc", engine="fdm")
    monkeypatch.setattr(bridge, "read_only_client", lambda *_a: pytest.fail("unexpected network"))
    with pytest.raises(bridge.BridgeCancelled):
        bridge.execute(envelope)

@pytest.mark.parametrize("mode", ["pcss_per_compute", "pcss_reserved", "pcss_runner",
                                   "headless", "remote-controlled", "remote", "pool"])
def test_execute_dispatches_selected_mode_and_publishes(scene_factory, tmp_path, monkeypatch, mode):
    import hashlib
    scene = scene_factory("fdm")
    scene_json = json.dumps(scene, separators=(",", ":"))
    inputs, output = tmp_path / "inputs", tmp_path / "output"
    inputs.mkdir(mode=0o700)
    output.mkdir(mode=0o700)
    events = []
    class FakeClient:
        def cpu_mpi_allocation(self):
            return dict(nodes=2, ranks_per_node=1, threads_per_rank=6)
        def __exit__(self, *_args):
            events.append("close")
        def compute(self, problem, *, engine, steps, result, checkpoint, **_kw):
            events.append(("compute", engine, steps, result))
            model = self._prepared_spatial_mpi[3]
            count = np.prod(model["cells"])
            return dict(state="succeeded", engine=engine, nodes=2, ranks=2,
                request_id="12345678-1234-1234-1234-123456789abc", solve_id="22345678-1234-1234-1234-123456789abc",
                task_id=1, expected_attempt_id="a", expected_slurm_job_id="2", summary={"steps": steps},
                outputs=dict(model=dict(model), ids=np.arange(count, dtype=np.uint64),
                    m=np.tile([1.,0.,0.], (count,1)), trajectory=np.ones((steps,9)),
                    resources=np.ones((2,3))))
        def mpi_reservation(self, *, mode, checkpoint, duration, model_version):
            events.append(("reserve", mode, model_version))
            client = self
            class Session:
                def open(self, **_kw): events.append("open")
                def compute(self, *args, **kwargs): return client.compute(*args, **kwargs)
                def release(self, **_kw): events.append("release")
            return Session()
    client = FakeClient()
    monkeypatch.setattr(bridge, "read_only_client", lambda *_args: (client, mode))
    defaults = dict(project_id=31, partition="standard", reserved_duration_minutes=240,
                    per_compute_time_limit="02:00:00")
    policy = dict(pcss_defaults=defaults)
    envelope = dict(schema=bridge.SCHEMA, scene_json=scene_json,
        scene_sha256=hashlib.sha256(scene_json.encode()).hexdigest(), policy=policy,
        local_api_url="http://127.0.0.1:3283", session_handle="session",
        input_directory=str(inputs), input_sha256={}, output_directory=str(output),
        run_id="12345678-1234-1234-1234-123456789abc", engine="fdm")
    receipt = bridge.execute(envelope)
    assert receipt["spec"]["mode"] == mode and receipt["spec"]["project_id"] == 31
    assert receipt["engine"] == "fdm" and receipt["steps"] == 4
    assert events[-1] == "close"
    assert ("compute", "fdm", 4, "fields") in events
    if mode == "pcss_per_compute":
        assert len(events) == 2
    else:
        assert events == [("reserve", mode, 2), "open", ("compute", "fdm", 4, "fields"), "release", "close"]
    assert all((output / "mpi" / name).is_file() for name in receipt["files"])

def test_cancelled_recovery_never_submits_a_new_solve(scene_factory, tmp_path, monkeypatch):
    import hashlib
    scene_json = json.dumps(scene_factory("fdm"))
    inputs, output = tmp_path / "inputs", tmp_path / "output"
    inputs.mkdir(mode=0o700)
    output.mkdir(mode=0o700)
    (output / "mpi").mkdir(mode=0o700)
    (output / "mpi" / "cancel").touch()
    events = []
    class FakeClient:
        def compute(self, *_a, **_kw): pytest.fail("unexpected solve")
        def __exit__(self, *_a): events.append("close")
    monkeypatch.setattr(bridge, "read_only_client", lambda *_a: (FakeClient(), "pcss_per_compute"))
    monkeypatch.setattr(bridge, "_release_unsubmitted", lambda *_a: events.append("release"))
    envelope = dict(schema=bridge.SCHEMA, scene_json=scene_json,
        scene_sha256=hashlib.sha256(scene_json.encode()).hexdigest(), policy={"pcss_defaults": {}},
        local_api_url="http://127.0.0.1:3283", session_handle="session",
        input_directory=str(inputs), input_sha256={}, output_directory=str(output), resume=True,
        run_id="12345678-1234-1234-1234-123456789abc", engine="fdm")
    with pytest.raises(bridge.BridgeCancelled):
        bridge.execute(envelope)
    assert events == ["release", "close"]


@pytest.mark.parametrize("backend", ["fem", "fdm"])
def test_authored_demag_study_uses_supported_spatial_model(tmp_path, monkeypatch, backend):
    monkeypatch.setenv("FULLMAG_FEM_MESH_CACHE_DIR", "")
    fm.reset()
    path = tmp_path / "study.py"
    grid = ('study.universe(mode="manual", size=(40e-9,30e-9,30e-9), center=(0,0,0))\n'
            'study.objects.mesh.defaults(order=1, maximum_element_size=10e-9)\n'
            'study.demag(model="airbox", variant="dirichlet")' if backend == "fem" else
            'body.mesh(cell_size=(5e-9,)*3)\nstudy.universe.mesh(cell_size=(5e-9,)*3)\nstudy.demag()')
    path.write_text(SOURCE.format(backend=backend, grid=grid,
        stages='study.stages.add_run(stage_id="run", until=4e-14)'))
    try:
        loaded = load_problem_from_script(path, lightweight_assets=True)
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        with bridge.prepare(scene, backend, tmp_path) as (_, steps, model):
            assert steps == 4 and model["schema"] == "fullmag.cpu_mpi.model.v2"
            assert model["engine"] == backend and model["demag"] is True
    finally:
        fm.reset()


@pytest.mark.parametrize("grid", [
    {"per_magnet": {"a": {"cell": [5e-9]*3}, "b": {"cell": [2e-9]*3}}},
    {"cell": [5e-9]*3, "default_cell": [2e-9]*3},
    {"cell": [5e-9]*3, "demag": {"strategy": "multilayer_convolution"}},
    {"cell": [5e-9]*3, "boundary_correction": "full"},
    {"cell": [5e-9]*3, "demag": {"fft_backend": "fftw"}},
    {"cell": [5e-9]*3, "demag": {"common_cell_size": [2e-9]*3}},
])
def test_spatial_fdm_rejects_nonuniform_or_unrepresented_policies(grid):
    from fullmag.live.microlab_mpi_spatial import _spatial_fdm
    ir = {"backend_policy": {"discretization_hints": {"fdm": grid, "fem": None, "hybrid": None}},
          "magnets": [{"name": "a"}, {"name": "b"}]}
    with pytest.raises(ValueError):
        _spatial_fdm(None, ir, {})


def test_preflight_rejection_is_limited_to_fresh_attempts(tmp_path, monkeypatch):
    from contextlib import contextmanager
    @contextmanager
    def invalid(*_args):
        raise ValueError("private diagnostic")
        yield
    monkeypatch.setattr(bridge, "prepare", invalid)
    with pytest.raises(bridge.BridgeRejected):
        with bridge._prepare_client({}, {"engine": "fdm"}, tmp_path, fresh=True):
            pass
    with pytest.raises(ValueError, match="private diagnostic"):
        with bridge._prepare_client({}, {"engine": "fdm"}, tmp_path, fresh=False):
            pass

def test_status_only_recovery_never_stages_or_submits_missing_identity(tmp_path):
    from fullmag.live.remote_engine_mpi import _Checkpoint, _solve
    from fullmag.live.microlab_pool import MicroLabPoolError
    ledger = _Checkpoint(tmp_path / "checkpoint")
    def forbidden(*_args, **_kwargs):
        pytest.fail("unexpected mutation or authorization")
    with pytest.raises(MicroLabPoolError, match="Missing original MPI submission"):
        _solve(ledger, forbidden, forbidden, {}, 1, 1, {}, forbidden, True, status_only=True)
    assert ledger.read("submission.json") is None

@pytest.mark.parametrize(("error", "reason"), [
    (ValueError("private diagnostic"), "policy_preflight_failed"),
    (ConnectionError("private diagnostic"), "environment_preflight_failed"),
    (bridge.BridgeEnvironmentError("private diagnostic"), "environment_preflight_failed"),
])
def test_preflight_rejection_exposes_only_allowlisted_category(tmp_path, monkeypatch, error, reason):
    from contextlib import contextmanager
    @contextmanager
    def prepared(*_args):
        yield object(), 1, {}
    def unavailable(*_args):
        raise error
    monkeypatch.setattr(bridge, "prepare", prepared)
    monkeypatch.setattr(bridge, "read_only_client", unavailable)
    with pytest.raises(bridge.BridgeRejected) as rejected:
        with bridge._prepare_client({}, {"engine": "fdm", "policy": {},
            "local_api_url": "http://localhost", "session_handle": "session"}, tmp_path, fresh=True):
            pass
    assert rejected.value.reason == reason
    assert "private diagnostic" not in str(rejected.value)


def test_stage_binding_rejects_replaced_handoff(tmp_path):
    p = tmp_path / "binding.json"
    previous = {"stage_id": "first", "files": {"m_final.json": "a" * 64}}
    started = bridge._binding(p, "run", "b" * 64, previous)
    assert bridge._binding(p, "run", "b" * 64, previous) == started
    with pytest.raises(ValueError, match="another study"):
        bridge._binding(p, "run", "b" * 64, dict(previous, stage_id="other"))
    with pytest.raises(ValueError, match="another study"):
        bridge._binding(p, "run", "b" * 64)


def test_handoff_requires_verified_files_before_reserving(tmp_path, monkeypatch, scene_factory):
    import hashlib
    scene = scene_factory("fdm")
    scene["revision"] = 3
    scene_json = json.dumps(scene)
    root = tmp_path / "attempt"
    inputs = tmp_path / "inputs"
    previous = root / "handoff"
    for folder in (root, inputs, previous):
        folder.mkdir(mode=0o700)
    hashes = {}
    for name in ("model.bin", "mpi.json", "m_final.json"):
        hashes[name] = bridge._write(previous / name, b"{}")["sha256"]
    (previous / "m_final.json").write_bytes(b"tampered")
    monkeypatch.setattr(bridge, "read_only_client", lambda *_: pytest.fail("contacted MicroLab"))
    envelope = dict(schema=bridge.SCHEMA, scene_json=scene_json, scene_sha256=hashlib.sha256(
        scene_json.encode()).hexdigest(), engine="fdm", run_id="12345678-1234-1234-1234-123456789abc",
        local_api_url="http://127.0.0.1:3283", session_handle="session", output_directory=str(root),
        input_directory=str(inputs), input_sha256={}, policy={"pcss_defaults": {}},
        handoff=dict(stage_id="first", stage_index=0, scene_sha256="b" * 64, files=hashes))
    with pytest.raises(bridge.BridgeRejected) as exc:
        bridge.execute(envelope)
    assert exc.value.reason == "model_preflight_failed"
