"""Round-trip and negative tests of uniform Ru IEC laws (C01/C02)."""
from copy import deepcopy
import json
from pathlib import Path

import pytest

from fullmag.model.couplings import CouplingRegistry, CouplingEndpoint
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import build_builder_from_scene_document, build_scene_document_from_builder
from fullmag.runtime.script_builder import export_builder_draft, rewrite_loaded_problem_script
from test_rkky_ab import MODEL, NM

LAW = {
    "version": "iec_table.v1", "material": "Ru", "series_id": "C01",
    "stack": "synthetic FM/Ru/FM", "source": "synthetic fixture", "conditions": "test",
    "temperature_k": 300.0, "interpolation": "linear", "thickness_unit": "m",
    "energy_unit": "J/m2", "thickness_uncertainty_m": 1e-11,
    "points": [
        {"d_m": d, "j1": j1, "j2": j2, "j1_error": 1e-6, "j2_error": 2e-6}
        for d, j1, j2 in [(6e-10, -5e-4, -1e-4), (8e-10, -2.5e-4, -2e-4),
                          (1e-9, 2.5e-4, 0.), (1.2e-9, 5e-4, 2e-4)]
    ],
}


def declare(law, **kw):
    return CouplingRegistry().interlayer_exchange(
        CouplingEndpoint.surface("a", "top"), CouplingEndpoint.surface("b", "bottom"),
        law=law, **{"spacer": "nm_id", "spacer_material": "Ru", **kw},
    )


def test_table_is_a_snapshot():
    supplied = deepcopy(LAW)
    c = declare(supplied)
    supplied["points"][0]["j1"] = 0.0
    exported = c.to_ir()
    exported["parameters"]["law"]["points"].clear()
    assert c.to_ir()["parameters"]["law"] == LAW


@pytest.mark.parametrize("kw", [{"J1": 0.0}, {"J2": 0.0}, {"spacer": None}, {"spacer_material": "Ta"}])
def test_one_source_per_physical_interface(kw):
    with pytest.raises(ValueError):
        declare(LAW, **kw)


@pytest.mark.parametrize("patch", [
    {"interpolation": "spline"}, {"energy_unit": "mJ/m2"}, {"thickness_unit": "nm"},
    {"series_id": " "}, {"source": ""}, {"conditions": ""}, {"material": "Ta"},
    {"temperature_k": -1}, {"thickness_uncertainty_m": float("inf")}, {"version": "v2"},
    {"points": LAW["points"][0:1]}, {"points": LAW["points"][::-1]},
    {"points": 2 * LAW["points"][:1]}, {"j2": 0.}, {"extrapolate": True},
])
def test_reject_invalid_series(patch):
    with pytest.raises(ValueError):
        declare({**LAW, **patch})


@pytest.mark.parametrize("patch", [
    {"j2": None}, {"j2": float("nan")}, {"d_m": 0.0}, {"j1": True},
    {"j1_error": -1.0}, {"j2_error": float("inf")}, {"material": "Ta"},
])
def test_reject_invalid_point(patch):
    law = deepcopy(LAW)
    law["points"][0].update(patch)
    with pytest.raises(ValueError):
        declare(law)


def roundtrip(tmp_path, law):
    script = tmp_path / "c.py"
    script.write_text(MODEL + f'study.couplings.interlayer_exchange(a, b, surface_selector="auto_facing", '
                      f'law={law!r}, coupling_id="iec", {NM})\n')
    loaded = load_problem_from_script(script, lightweight_assets=True)
    draft = export_builder_draft(loaded)
    scene = build_scene_document_from_builder(draft)
    rebuilt = build_builder_from_scene_document(scene)
    assert scene["couplings"] == rebuilt["couplings"] == draft["couplings"]
    original = loaded.problem.to_ir(include_geometry_assets=False)
    params = original["couplings"][0]["parameters"]
    assert params["kind"] == "interlayer_exchange_table" and params["law"] == law
    assert params["binding"]["version"] == "table_iec.v1"
    assert "j1" not in params and "j2" not in params
    path = tmp_path / "recreated.py"
    path.write_text(rewrite_loaded_problem_script(loaded)["rendered_source"])
    restored = load_problem_from_script(path, lightweight_assets=True).problem.to_ir(
        include_geometry_assets=False
    )
    for key in ("couplings", "physics_objects", "geometry"):
        assert restored[key] == original[key]


def test_scene_roundtrip(tmp_path):
    roundtrip(tmp_path, LAW)


def test_published_ru_series_roundtrip(tmp_path):
    path = Path(__file__).resolve().parents[3] / "docs/validation/rkky/ru-py-2007.json"
    law = json.loads(path.read_text(encoding="utf-8"))
    assert len(law["points"]) == 27
    assert law["points"][2] == {"d_m": 4.9e-10, "j1": -377e-6, "j2": -513e-6, "j1_error": 69e-6}
    assert law["points"][16]["j1"] == -113e-6
    roundtrip(tmp_path, law)
