"""Treat pre-solve automatic mesh settings as authored FEM intent."""

import pytest

import fullmag as fm
from fullmag import world
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.scene_document_ir import scene_document_to_execution_config
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
)


SCRIPT = """import fullmag as fm

study = fm.study("auto_airbox")
study.engine("fem")
study.device("cpu")
study.universe(mode="auto", padding=(20e-9, 20e-9, 20e-9))
study.airbox.auto(True, field_atol=2000, field_rtol=0.01, max_dofs=100000)
body = study.geometry(fm.Box((20e-9, 20e-9, 5e-9)), name="film", object_id="layer-a")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.02
body.m = fm.texture.uniform(0, 0, 1)
body.mesh.auto(True)
study.exchange()
study.demag(realization="poisson_robin")
study.stages.add_relax(stage_id="initial", algorithm="projected_gradient_bb", max_steps=1)
"""


def load(path):
    loaded = load_problem_from_script(path, lightweight_assets=True)
    intent = loaded.problem.runtime_metadata["mesh_workflow"]["automatic"]
    return loaded, intent


def test_script_and_scene_roundtrip(tmp_path):
    path = tmp_path / "study.py"
    path.write_text(SCRIPT)
    loaded, expected = load(path)
    assert expected == {
        "airbox": {"field_atol": 2000, "field_rtol": 0.01, "max_dofs": 100000},
        "body_object_ids": ["layer-a"],
    }
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    assert scene["study"]["automatic_mesh"] == expected
    for exported in (render_loaded_problem_as_script(loaded), render_scene_document_as_script(scene)):
        assert "study.airbox.auto(True," in exported
        assert 'study.objects.mesh.by_id("layer-a").auto(True)' in exported
        path.write_text(exported)
        assert load(path)[1] == expected


def test_curved_body_sizing_keeps_registration_separate_from_shape_parameters(tmp_path):
    path = tmp_path / "ellipsoid.py"
    path.write_text(SCRIPT.replace("fm.Box((20e-9, 20e-9, 5e-9))", "fm.Ellipsoid(10e-9, 8e-9, 3e-9)"))
    loaded, expected = load(path)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    geometry = scene["objects"][0]["geometry"]
    assert geometry["geometry_name"] == "film_geom"
    assert geometry["geometry_params"] == {"rx": 10e-9, "ry": 8e-9, "rz": 3e-9}
    scene["objects"][0]["name"] = "renamed film"
    path.write_text(render_scene_document_as_script(scene))
    reloaded, intent = load(path)
    assert intent == expected
    assert reloaded.problem.magnets[0].geometry.geometry_name == "film_geom"


def test_managed_scene_preserves_automatic_mesh_intent(tmp_path):
    path = tmp_path / "study.py"
    path.write_text(SCRIPT)
    loaded, expected = load(path)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    config = scene_document_to_execution_config(
        scene,
        requested_backend="fem",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
        source_root=tmp_path,
    )
    metadata = config["ir"]["problem_meta"]["runtime_metadata"]
    assert metadata["mesh_workflow"]["automatic"] == expected
    assert config["study_pipeline"]
    assert config["ir"].get("geometry_assets") is None


def test_manual_airbox_from_inspector_roundtrips_after_disabling_auto(tmp_path):
    from fullmag.runtime.script_builder.direct_problem import materialize_loaded_problem

    path = tmp_path / "manual.py"
    path.write_text(SCRIPT)
    loaded, _ = load(path)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    del scene["study"]["automatic_mesh"]["airbox"]
    box = {
        "mode": "manual", "size": [80e-9, 60e-9, 40e-9], "center": [0.0] * 3,
        "padding": [0.0] * 3,
        "airbox_hmax": 4.8e-9, "airbox_hmin": 0.4e-9, "airbox_growth_rate": 1.5,
        "airbox_grading": "geometric", "airbox_curvature_factor": 0.15,
        "airbox_narrow_region_resolution": 4.0,
    }
    scene["study"]["universe_mesh"] = scene["universe"] = box
    direct = materialize_loaded_problem(scene, source_root=tmp_path, lightweight_assets=True)
    path.write_text(render_scene_document_as_script(scene))
    exported, _ = load(path)
    for problem in (direct.problem, exported.problem):
        universe = problem.runtime_metadata["study_universe"]
        assert {key: universe[key] for key in box} == box
        assert problem.runtime_metadata["mesh_workflow"]["automatic"] == {"body_object_ids": ["layer-a"]}


def test_approved_universe_is_fixed_while_mesh_sizing_stays_automatic(tmp_path):
    from fullmag.runtime.script_builder.direct_problem import materialize_loaded_problem

    path = tmp_path / "approved.py"
    path.write_text(SCRIPT)
    loaded, intent = load(path)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    approved = {
        "mode": "manual", "size": [80e-9, 70e-9, 60e-9], "center": [1e-9, -2e-9, 0.0],
        "padding": [20e-9] * 3,
    }
    scene["study"]["universe_mesh"] = scene["universe"] = approved
    direct = materialize_loaded_problem(scene, source_root=tmp_path, lightweight_assets=True)
    path.write_text(render_scene_document_as_script(scene))
    exported, _ = load(path)
    for problem in (direct.problem, exported.problem):
        universe = problem.runtime_metadata["study_universe"]
        assert {key: universe[key] for key in approved} == approved
        assert problem.runtime_metadata["mesh_workflow"]["automatic"] == intent


def test_disable_removes_only_the_selected_policy():
    fm.reset()
    study = fm.study("auto_off")
    study.engine("fem")
    body = study.geometry(fm.Box((20e-9, 20e-9, 5e-9)), name="film")
    body.mesh(maximum_element_size=2e-9)
    study.airbox.auto(True)
    body.mesh.auto(True)
    study.airbox.auto(False)
    assert world._collect_mesh_workflow_metadata()["automatic"] == {"body_object_ids": ["film"]}
    body.mesh.auto(False)
    workflow = world._collect_mesh_workflow_metadata()
    assert "automatic" not in workflow
    assert workflow["per_geometry"][0]["maximum_element_size"] == 2e-9


@pytest.mark.parametrize("kwargs", [
    {"field_atol": 0.0}, {"field_rtol": float("nan")}, {"max_dofs": False},
])
def test_invalid_airbox_tolerance(kwargs):
    fm.reset()
    with pytest.raises(ValueError):
        fm.study().airbox.auto(True, **kwargs)
