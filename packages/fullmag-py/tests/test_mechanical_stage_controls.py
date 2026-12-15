"""Mechanical Run/Relax authoring controls and script round trips."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

import fullmag as fm
from fullmag.model.study import Relaxation, TimeEvolution
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
)


def _load(tmp_path: Path, name: str, source: str):
    path = tmp_path / f"{name}.py"
    path.write_text(source, encoding="utf-8")
    return load_problem_from_script(path, lightweight_assets=True)


def _mechanical_policy(stage) -> dict[str, object]:
    ir = stage.problem.to_ir(include_geometry_assets=False)
    return ir["problem_meta"]["runtime_metadata"].get("mechanical_policy", {})


def _fem_source() -> str:
    return '''import fullmag as fm
study = fm.study("rho_inf_stage_controls")
study.engine("fem")
study.device("cpu", precision="double")
bar = study.solid(fm.Box(size=(50e-9, 10e-9, 10e-9)), name="bar")
bar.elasticity = fm.Elasticity.isotropic(rho=1100.0, E=1.0e7, nu=0.35)
bar.mechanical_bc.clamped(faces=("x-",))
study.stages.add_run(
    until=1e-10, stage_id="zero", mechanics="elastodynamics",
    mechanical_scheme="generalized_alpha", rho_inf=0.0,
)
study.stages.add_run(
    until=2e-10, stage_id="auto", mechanics="elastodynamics",
    mechanical_scheme="auto", rho_inf=0.35,
)
study.stages.add_run(
    until=3e-10, stage_id="central", mechanics="elastodynamics",
    mechanical_scheme="central_difference",
)
study.stages.add_run(until=4e-10, stage_id="default", mechanics="elastodynamics")
'''


def test_rho_inf_validation_and_explicit_zero() -> None:
    assert TimeEvolution(dynamics=fm.LLG(), outputs=(), rho_inf=0.0).rho_inf == 0.0
    assert TimeEvolution(dynamics=fm.LLG(), outputs=(), rho_inf=1.0).rho_inf == 1.0
    assert TimeEvolution(dynamics=fm.LLG(), outputs=()).rho_inf is None
    for bad in (-0.01, 1.01, float("nan"), float("inf")):
        with pytest.raises(ValueError, match="rho_inf"):
            TimeEvolution(dynamics=fm.LLG(), outputs=(), rho_inf=bad)
    with pytest.raises(TypeError, match="rho_inf"):
        TimeEvolution(dynamics=fm.LLG(), outputs=(), rho_inf=True)
    assert fm.run_stage(1e-12, rho_inf=0.0).rho_inf == 0.0
    with pytest.raises(ValueError, match="rho_inf"):
        fm.run_stage(1e-12, rho_inf=1.01)


def test_mechanical_layout_literal_and_import_alias() -> None:
    assert fm.lebedev == "lebedev_4grid"
    assert Relaxation(outputs=(), mechanical_layout=fm.lebedev).mechanical_layout == "lebedev_4grid"
    assert (
        TimeEvolution(dynamics=fm.LLG(), outputs=(), mechanical_layout="lebedev_4grid")
        .mechanical_layout
        == "lebedev_4grid"
    )
    with pytest.raises(ValueError, match="mechanical_layout"):
        Relaxation(outputs=(), mechanical_layout="lebedev")


def test_rho_inf_round_trips_and_missing_value_preserves_backend_default(tmp_path: Path) -> None:
    loaded = _load(tmp_path, "rho_inf", _fem_source())
    expected = [_mechanical_policy(stage) for stage in loaded.stages]
    assert expected[0]["rho_inf"] == 0.0
    assert expected[0]["mechanical_scheme"] == "generalized_alpha"
    assert expected[1]["rho_inf"] == 0.35
    assert "rho_inf" not in expected[2]
    assert "rho_inf" not in expected[3]

    scene = json.loads(json.dumps(build_scene_document_from_builder(export_builder_draft(loaded))))
    for index, rendered in enumerate(
        (
            render_loaded_problem_as_script(loaded),
            render_scene_document_as_script(scene),
        )
    ):
        assert "rho_inf=0.0" in rendered
        assert "rho_inf=0.35" in rendered
        replayed = _load(tmp_path, f"rho_inf_replay_{index}", rendered)
        assert [_mechanical_policy(stage) for stage in replayed.stages] == expected


def test_nested_mechanics_payload_and_explicit_rho_inf_clear(tmp_path: Path) -> None:
    loaded = _load(tmp_path, "rho_nested", _fem_source())
    scene = json.loads(json.dumps(build_scene_document_from_builder(export_builder_draft(loaded))))
    nodes = scene["study"]["study_pipeline"]["nodes"]
    run_payload = nodes[0]["payload"]
    run_payload.pop("mechanical_scheme", None)
    run_payload.pop("rho_inf", None)
    run_payload["mechanics"] = {
        "kind": "elastodynamics",
        "mechanical_scheme": "generalized_alpha",
        "rho_inf": 0.0,
    }
    rendered = render_scene_document_as_script(scene)
    assert "mechanical_scheme='generalized_alpha'" in rendered or 'mechanical_scheme="generalized_alpha"' in rendered
    assert "rho_inf=0.0" in rendered
    replayed = _load(tmp_path, "rho_nested_replay", rendered)
    assert _mechanical_policy(replayed.stages[0])["rho_inf"] == 0.0

    cleared = render_loaded_problem_as_script(
        loaded,
        overrides={
            "stages": [
                {
                    "mechanics": {
                        "kind": "elastodynamics",
                        "mechanical_scheme": "generalized_alpha",
                        "rho_inf": None,
                    }
                }
            ]
        },
    )
    cleared_loaded = _load(tmp_path, "rho_cleared_replay", cleared)
    assert "rho_inf=0.0" not in cleared
    assert "rho_inf" not in _mechanical_policy(cleared_loaded.stages[0])


def test_mechanical_layout_round_trips_for_cpu_fdm_run_and_relax(tmp_path: Path) -> None:
    source = '''import fullmag as fm
study = fm.study("mechanical_layout_stage_controls")
study.engine("fdm")
study.device("cpu", precision="double")
plate = study.solid(fm.Box(80e-9, 80e-9, 40e-9), name="plate")
plate.elasticity = fm.Elasticity.isotropic(rho=2200.0, E=73e9, nu=0.17)
study.stages.add_relax(
    stage_id="relax", mechanics="quasistatic", mechanical_layout=fm.lebedev,
)
study.stages.add_run(
    5e-12, stage_id="run", mechanics="elastodynamics",
    mechanical_scheme="verlet", mechanical_layout="lebedev_4grid",
)
'''
    loaded = _load(tmp_path, "layout", source)
    expected = [_mechanical_policy(stage) for stage in loaded.stages]
    assert [policy["mechanical_layout"] for policy in expected] == [
        "lebedev_4grid",
        "lebedev_4grid",
    ]

    scene = json.loads(json.dumps(build_scene_document_from_builder(export_builder_draft(loaded))))
    for index, rendered in enumerate(
        (
            render_loaded_problem_as_script(loaded),
            render_scene_document_as_script(scene),
        )
    ):
        assert rendered.count("mechanical_layout=") == 2
        replayed = _load(tmp_path, f"layout_replay_{index}", rendered)
        assert [_mechanical_policy(stage) for stage in replayed.stages] == expected

    cleared = render_loaded_problem_as_script(
        loaded,
        overrides={
            "stages": [
                {
                    "mechanics": {
                        "kind": "quasistatic_elasticity",
                        "mechanical_layout": None,
                    }
                }
            ]
        },
    )
    cleared_loaded = _load(tmp_path, "layout_cleared_replay", cleared)
    assert "mechanical_layout" not in _mechanical_policy(cleared_loaded.stages[0])
    assert _mechanical_policy(cleared_loaded.stages[1])["mechanical_layout"] == "lebedev_4grid"
