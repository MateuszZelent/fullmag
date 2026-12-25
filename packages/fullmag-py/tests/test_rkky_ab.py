"""RKKY A01, B01, B02 and R02. Native operator tests live in fullmag-runner."""
import pytest

import fullmag as fm
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import build_scene_document_from_builder, build_builder_from_scene_document
from fullmag.runtime.script_builder import export_builder_draft, rewrite_loaded_problem_script

MODEL = """
import fullmag as fm
study = fm.study("physical_spacer")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(2e-9, 2e-9, 2e-9)
a = study.geometry(fm.Box(20e-9,20e-9,2e-9).translate((0,0,1e-9)), name="a")
b = study.geometry(fm.Box(20e-9,20e-9,2e-9).translate((0,0,4e-9)), name="b")
for layer in (a,b):
    layer.Ms = 1e6
    layer.Aex = 1e-11
    layer.alpha = 0.1
study.geometry_object(fm.Box(20e-9,20e-9,1e-9).translate((0,0,2.5e-9)),
                      name="Ru layer", geometry_name="ru_volume", object_id="nm_id", type="conductor")
study.exchange()
study.disable_demag()
"""
NM = 'spacer="nm_id", spacer_material="Ru", spacer_thickness_m=1e-9'


def load(tmp_path, method, kwargs, model=MODEL):
    path = tmp_path / "rkky.py"
    path.write_text(model + f'study.couplings.{method}(a.surface("top"), b.surface("bottom"), '
                    f'J1=-0.5e-3, coupling_id="iec", {kwargs})\n')
    return load_problem_from_script(path, lightweight_assets=True)


@pytest.mark.parametrize("method,kwargs", [
    ("rkky", ""), ("rkky", 'execution="iec_v1"'),
    ("rkky", 'execution="iec_v1", ' + NM),
    ("interlayer_exchange", NM), ("interlayer_exchange", "J2=-2e-4, " + NM),
])
def test_rkky_roundtrip(tmp_path, method, kwargs):
    loaded = load(tmp_path, method, kwargs)
    draft = export_builder_draft(loaded)
    scene = build_scene_document_from_builder(draft)
    rebuilt = build_builder_from_scene_document(scene)
    assert scene["couplings"] == rebuilt["couplings"] == draft["couplings"]
    original = loaded.problem.to_ir(include_geometry_assets=False)
    coupling, = original["couplings"]
    assert coupling["kind"] == ("interlayer_exchange" if kwargs else "rkky")
    params = coupling["parameters"]
    if kwargs:
        assert params["binding"]["version"] == "constant_iec.v1"
        assert params["binding"]["requested_kind"] == method
        if method == "rkky":
            assert params["j2"] == 0.0
        if NM in kwargs:
            assert params["binding"]["spacer"] == {
                "object_id": "nm_id", "material": "Ru", "thickness_m": 1e-9,
            }
    else:
        assert "binding" not in params
    path = tmp_path / "exported.py"
    path.write_text(rewrite_loaded_problem_script(loaded)["rendered_source"])
    restored = load_problem_from_script(path, lightweight_assets=True).problem.to_ir(
        include_geometry_assets=False
    )
    for key in ("couplings", "physics_objects", "geometry"):
        assert restored[key] == original[key]


@pytest.mark.parametrize("method,kwargs,reason", [
    ("rkky", NM, "iec_v1"),
    ("rkky", 'execution="wrong"', "iec_v1"),
    ("interlayer_exchange", 'spacer="nm_id"', "spacer_material"),
    ("interlayer_exchange", NM.replace("nm_id", "missing"), "conductor"),
    ("interlayer_exchange", NM.replace("1e-9", "-1e-9"), "positive"),
    ("interlayer_exchange", NM.replace("1e-9", 'float("nan")'), "finite"),
    ("interlayer_exchange", 'J2=float("inf")', "finite"),
])
def test_rkky_invalid_binding(tmp_path, method, kwargs, reason):
    with pytest.raises((ValueError, RuntimeError), match=reason):
        load(tmp_path, method, kwargs)
