"""A declared time evolution must keep its own inputs and authored end time."""
from dataclasses import replace
import json

import pytest

import fullmag as fm


@pytest.fixture(autouse=True)
def reset_world():
    fm.reset()
    yield
    fm.reset()


def declared(engine, *, outputs=False, spatial=False, domain=False):
    s = fm.study("single-run")
    s.engine(engine)
    s.device("cpu", precision="double")
    if engine == "fdm":
        s.cell(5e-9, 5e-9, 5e-9)
    else:
        if domain:
            s.universe(mode="manual", size=(80e-9, 80e-9, 40e-9), center=(0., 0., 0.))
        s.objects.mesh.defaults(order=1, maximum_element_size=5e-9)
        s.demag(model="airbox", variant="dirichlet")
    shape = fm.Cylinder(radius=20e-9, height=10e-9) if spatial else fm.Box(40e-9, 20e-9, 10e-9)
    body = s.geometry(shape, name="film")
    body.Ms = 800e3
    body.Aex = 13e-12
    body.alpha = .02
    body.m = fm.texture.uniform(1, 0, 0)
    s.solver(integrator="rk4", fix_dt=1e-14)
    if outputs:
        s.save("m", every=1e-14)
    s.stages.add_run(stage_id="run1", until=4e-14)
    return s


@pytest.mark.parametrize("engine", ["fdm", "fem"])
def test_declared_run_uses_snapshot_and_requires_exact_end_time(engine):
    s = declared(engine)
    original = s.to_problem(stage_index=0)
    s.b_ext(0.0, 0.0, 0.002)
    value = fm.export_microlab_cpu_mpi_problem(s, engine=engine, steps=4)
    assert value == fm.export_microlab_cpu_mpi_problem(original, engine=engine, steps=4)
    assert json.loads(value)["field_a_m"] == [0., 0., 0.]
    for count in (3, 5):
        with pytest.raises(ValueError, match="duration"):
            fm.export_microlab_cpu_mpi_problem(s, engine=engine, steps=count)


def test_one_spatial_stage_preserves_the_mask():
    s = declared("fdm", spatial=True)
    value = json.loads(fm.export_microlab_cpu_mpi_problem(s, engine="fdm", steps=4))
    assert value["schema"] == "fullmag.cpu_mpi.model.v2"
    assert value["payload_bytes"] == 8 * 8 * 2 * 40


def test_do_not_collapse_multiple_stages():
    s = declared("fdm")
    s.stages.add_run(stage_id="run2", until=8e-14)
    with pytest.raises(ValueError):
        fm.export_microlab_cpu_mpi_problem(s, engine="fdm", steps=8)


def test_do_not_drop_requested_fields():
    with pytest.raises(ValueError):
        fm.export_microlab_cpu_mpi_problem(declared("fdm", outputs=True), engine="fdm", steps=4)


def test_mesh_workflow_must_only_repeat_the_linear_mesh_settings():
    p = declared("fem").to_problem(stage_index=0)
    for change in (dict(operations=[{"kind": "refine"}]), dict(build_requested=True),
                   dict(per_geometry=[]), dict(fem={"hmax": 7e-9, "order": 1, "mesh": None})):
        metadata = dict(p.runtime_metadata, mesh_workflow={**p.runtime_metadata["mesh_workflow"], **change})
        with pytest.raises(ValueError):
            fm.export_microlab_cpu_mpi_problem(replace(p, runtime_metadata=metadata), engine="fem", steps=4)


@pytest.mark.parametrize("spatial", [False, True])
def test_declared_fem_domain_keeps_the_airbox(spatial, monkeypatch):
    pytest.importorskip("gmsh")
    monkeypatch.setenv("FULLMAG_FEM_MESH_CACHE_DIR", "")
    s = declared("fem", spatial=spatial, domain=True)
    p = s.to_problem(stage_index=0)
    assert p.runtime_metadata["mesh_workflow"]["domain_mesh_mode"] == "generated_shared_domain_mesh"
    model = json.loads(fm.export_microlab_cpu_mpi_problem(s, engine="fem", steps=4))
    assert model["schema"] == "fullmag.cpu_mpi.model.v2" and model["demag"]
    assert model["nvertices"] > 4 and model["ntets"] > 1
    assert model["cells"] == [0, 0, 0]
    for key, value in (("domain_mesh_mode", "explicit_shared_domain_mesh"), ("build_target", "mesh")):
        workflow = {**p.runtime_metadata["mesh_workflow"], key: value}
        bad = replace(p, runtime_metadata={**p.runtime_metadata, "mesh_workflow": workflow})
        with pytest.raises(ValueError, match="mesh workflow"):
            fm.export_microlab_cpu_mpi_problem(bad, engine="fem", steps=4)
