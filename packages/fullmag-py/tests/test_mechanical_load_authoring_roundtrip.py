from __future__ import annotations

import json

import numpy as np
import pytest

import fullmag as fm
from fullmag.model.mechanics import MechanicalLoad
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.scene_document_ir import scene_document_to_problem_ir
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
)


def test_mechanical_load_validation_and_ir_roundtrip() -> None:
    loads = (
        MechanicalLoad(kind="body_force", f=(1.0, -2.0, 3.0)),
        MechanicalLoad(kind="prescribed_strain", strain=(1e-4, 2e-4, 3e-4, 4e-4, 5e-4, 6e-4)),
        MechanicalLoad(kind="prescribed_stress", stress=(1e6, 2e6, 3e6, 4e6, 5e6, 6e6)),
    )
    assert MechanicalLoad(kind="body_force", f=np.asarray([1.0, -2.0, 3.0])) == loads[0]
    assert [MechanicalLoad.from_ir(load.to_ir()) for load in loads] == list(loads)
    assert loads[0].to_ir() == {"kind": "body_force", "f": [1.0, -2.0, 3.0]}
    assert loads[1].to_ir() == {
        "kind": "prescribed_strain",
        "strain": [1e-4, 2e-4, 3e-4, 4e-4, 5e-4, 6e-4],
    }
    assert loads[2].to_ir() == {
        "kind": "prescribed_stress",
        "stress": [1e6, 2e6, 3e6, 4e6, 5e6, 6e6],
    }

    with pytest.raises(ValueError, match="3 components"):
        MechanicalLoad(kind="body_force", f=(1.0, 2.0))
    with pytest.raises(ValueError, match="6 components"):
        MechanicalLoad(kind="prescribed_strain", strain=(0.0,) * 5)
    with pytest.raises(ValueError, match="finite"):
        MechanicalLoad(kind="prescribed_stress", stress=(0.0, 0.0, float("nan"), 0.0, 0.0, 0.0))
    with pytest.raises(ValueError, match="only accepts f"):
        MechanicalLoad(kind="body_force", f=(1.0, 2.0, 3.0), strain=(0.0,) * 6)
    with pytest.raises(ValueError, match="requires strain"):
        MechanicalLoad(kind="prescribed_strain")
    with pytest.raises(ValueError, match="unexpected fields"):
        MechanicalLoad.from_ir({"kind": "body_force", "f": [1.0, 2.0, 3.0], "stress": [0.0] * 6})


def test_mechanical_loads_roundtrip_through_problem_scene_and_both_exports(tmp_path) -> None:
    source = """
import fullmag as fm
study = fm.study("mechanical_loads_roundtrip")
study.engine("fdm")
study.device("cpu", precision="double")
study.objects.mesh.defaults(cell_size=(5e-9, 5e-9, 5e-9))
body = study.solid(fm.Box(size=(20e-9, 20e-9, 20e-9)), name="body")
body.elasticity = fm.Elasticity.isotropic(rho=2700.0, E=70e9, nu=0.33)
study.add(fm.MechanicalLoad(kind="body_force", f=(1.0, -2.0, 3.0)))
study.add(fm.MechanicalLoad(kind="prescribed_strain", strain=(1e-4, 2e-4, 3e-4, 4e-4, 5e-4, 6e-4)))
study.add(fm.MechanicalLoad(kind="prescribed_stress", stress=(1e6, 2e6, 3e6, 4e6, 5e6, 6e6)))
"""
    source_path = tmp_path / "mechanical_loads_source.py"
    source_path.write_text(source, encoding="utf-8")
    loaded = load_problem_from_script(source_path, lightweight_assets=True)
    expected = [
        {"kind": "body_force", "f": [1.0, -2.0, 3.0]},
        {"kind": "prescribed_strain", "strain": [1e-4, 2e-4, 3e-4, 4e-4, 5e-4, 6e-4]},
        {"kind": "prescribed_stress", "stress": [1e6, 2e6, 3e6, 4e6, 5e6, 6e6]},
    ]
    assert loaded.problem.to_ir(include_geometry_assets=False)["mechanical_loads"] == expected

    draft = export_builder_draft(loaded)
    assert draft["mechanical_loads"] == expected
    scene = json.loads(json.dumps(build_scene_document_from_builder(draft)))
    assert scene["mechanical_loads"] == expected
    scene["mechanical_loads"][0].update(source="catalog", metadata={"units": "N/m3"})
    scene_ir = scene_document_to_problem_ir(
        scene,
        requested_backend="fdm",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
    )
    assert scene_ir["mechanical_loads"] == expected

    for label, script in (
        ("loaded", render_loaded_problem_as_script(loaded)),
        ("scene", render_scene_document_as_script(scene)),
    ):
        assert script.count("fm.MechanicalLoad(") == 3
        roundtrip_path = tmp_path / f"mechanical_loads_{label}_roundtrip.py"
        roundtrip_path.write_text(script, encoding="utf-8")
        reloaded = load_problem_from_script(roundtrip_path, lightweight_assets=True)
        assert reloaded.problem.to_ir(include_geometry_assets=False)["mechanical_loads"] == expected

    cleared_from_loaded = render_loaded_problem_as_script(
        loaded, overrides={"mechanical_loads": []}
    )
    cleared_loaded_path = tmp_path / "mechanical_loads_clear_loaded.py"
    cleared_loaded_path.write_text(cleared_from_loaded, encoding="utf-8")
    cleared_loaded = load_problem_from_script(cleared_loaded_path, lightweight_assets=True)
    assert cleared_loaded.problem.to_ir(include_geometry_assets=False)["mechanical_loads"] == []

    cleared_scene = {**scene, "mechanical_loads": []}
    cleared_scene_script = render_scene_document_as_script(cleared_scene)
    cleared_scene_path = tmp_path / "mechanical_loads_clear_scene.py"
    cleared_scene_path.write_text(cleared_scene_script, encoding="utf-8")
    cleared_from_scene = load_problem_from_script(cleared_scene_path, lightweight_assets=True)
    assert cleared_from_scene.problem.to_ir(include_geometry_assets=False)["mechanical_loads"] == []
