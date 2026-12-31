"""Distributed resources must leave the entire local Study unchanged."""

from pathlib import Path
import pytest

import fullmag as fm
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.scene_document_ir import scene_document_to_problem_ir
from fullmag.runtime.script_builder import export_builder_draft, render_scene_document_as_script

MODEL = """
import fullmag as fm
study = fm.study("mpi-parity")
study.engine({backend!r})
study.device("cpu", precision="double")
{resources}
film = study.geometry(fm.Cylinder(radius=20e-9, height=4e-9), name="film", object_id="film")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1, 0, 0)
cap = study.geometry(fm.Box(20e-9, 10e-9, 2e-9).translate((0, 0, 6e-9)), name="cap", object_id="cap")
cap.Ms = 500e3
cap.Aex = 9e-12
cap.alpha = 0.05
cap.m = fm.texture.uniform(0, 1, 0)
study.field_drives.add(fm.RegionalFieldDrive(
    id="global-sinc", name="Global sinc", target=fm.FieldTarget.global_domain(),
    amplitude_B_T=1e-3, direction=(0, 1, 0), spatial_profile=fm.UniformFieldProfile(),
    waveform=fm.SincPulse(cutoff_hz=20e9, t0=100e-12), time_origin="stage_local",
    activation=fm.DriveActivation.stage_ids(["excite"]),
))
study.stages.add_relax(stage_id="relax", max_steps=2, dt=1e-15)
study.stages.add_run(stage_id="excite", until=4e-12)
"""

MESH_MODEL = """
import fullmag as fm
study = fm.study("tetra-parity")
study.engine({backend!r})
study.device("cpu", precision="double")
{resources}
body = study.geometry(fm.Box(20e-9, 10e-9, 10e-9), name="body", object_id="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.02
body.m = fm.texture.uniform(1, 0, 0)
study.objects.mesh.defaults(order=1, maximum_element_size=20e-9, source={mesh!r})
study.solver(integrator="heun", fix_dt=1e-15)
study.save("m", every=1e-15)
study.stages.add_run(stage_id="heun", until=4e-15)
"""


@pytest.fixture(autouse=True)
def reset_world():
    fm.reset()
    yield
    fm.reset()


@pytest.mark.parametrize(
    ("backend", "model"),
    [("fem", MODEL), ("fdm", MODEL), ("fem", MESH_MODEL)],
    ids=["fem", "fdm", "imported-mesh"],
)
def test_mpi_study_parity(tmp_path: Path, backend: str, model: str) -> None:
    engine = fm.remote_engine(
        device="cpu", partition="standard", num_cpus=6, memory_gb=24,
        cpu_mpi={"nodes": 5, "ranks_per_node": 1, "fabric": "infiniband_required"},
    )
    resources = engine.cpu_mpi_resources(pool_id="test-pool").to_ir()

    def ir(source: str):
        fm.reset()
        script = tmp_path / "model.py"
        script.write_text(source, encoding="utf-8")
        loaded = load_problem_from_script(script, lightweight_assets=True)
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        result = scene_document_to_problem_ir(
            scene, requested_backend=backend, requested_device="cpu",
            requested_precision="double", requested_mode="strict", source_root=tmp_path)
        return result, render_scene_document_as_script(scene, _source_root=tmp_path)

    asset = Path(__file__).resolve().parents[3] / "examples/assets/zhang_li_skew_tetra_r0.mesh.json"
    mesh = tmp_path / asset.name
    if model is MESH_MODEL:
        mesh.write_bytes(asset.read_bytes())
    source = model.format(backend=backend, mesh=mesh.name, resources="")
    baseline, ref_script = ir(source)
    mpi, script = ir(model.format(
        backend=backend, mesh=mesh.name,
        resources=f"study.resources(fm.ComputeResources.from_ir({resources!r}))",
    ))
    for single, distributed in [(baseline, mpi), (ir(ref_script)[0], ir(script)[0])]:
        meta = distributed["problem_meta"]["runtime_metadata"]
        assert meta.pop("compute_resources") == resources
        assert single == distributed
        stages = meta["study_pipeline"]["nodes"]
        if model is MESH_MODEL:
            assert stages[0]["payload"]["integrator"] == "heun"
            assert mesh.name in script
            assert Path(meta["mesh_workflow"]["default_mesh"]["source"]).resolve() == mesh
        else:
            assert len(distributed["materials"]) == 2
            assert len(distributed["field_drives"]) == 1
            assert [step["id"] for step in stages] == ["relax", "excite"]


@pytest.mark.parametrize("device", ["gpu", "cuda:0"])
@pytest.mark.parametrize("resources_first", [False, True])
def test_mpi_resources_reject_forced_gpu_in_both_orders(device: str, resources_first: bool) -> None:
    engine = fm.remote_engine(
        device="cpu", partition="standard", num_cpus=6, memory_gb=24,
        cpu_mpi={"nodes": 5, "ranks_per_node": 1, "fabric": "infiniband_required"},
    )
    resources = engine.cpu_mpi_resources(pool_id="test-pool")
    study = fm.study("mpi-device-conflict")
    if resources_first:
        study.resources(resources)
        with pytest.raises(ValueError, match="execution_intent_conflict.*distributed CPU"):
            study.device(device)
        study.device("cpu")
    else:
        study.device(device)
        with pytest.raises(ValueError, match="execution_intent_conflict.*distributed CPU"):
            study.resources(resources)
        study.device("cpu")
        study.resources(resources)
