"""Spatial Ru IEC thickness maps, validation and lossless authoring round trips."""
from copy import deepcopy
import math

import pytest

from fullmag.model.couplings import CouplingEndpoint, CouplingRegistry, InterlayerExchangeCoupling
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import build_builder_from_scene_document, build_scene_document_from_builder
from fullmag.runtime.script_builder import export_builder_draft, materialize_loaded_problem, rewrite_loaded_problem_script
from test_rkky_ab import MODEL
from test_rkky_c import LAW


def thickness_map(interpolation="bilinear"):
    return {
        "version": "ru_thickness_map.v1",
        "interpolation": interpolation,
        "x_m": [-2e-9, 0.0, 2e-9],
        "y_m": [-1e-9, 1e-9],
        "values_m": ([[6e-10, 8e-10, 1e-9], [8e-10, 1e-9, 1.2e-9]]
                     if interpolation == "bilinear" else [[6e-10, 1.2e-9]]),
    }


def declare(mapping, **kwargs):
    return CouplingRegistry().interlayer_exchange(
        CouplingEndpoint.surface("a", "top"), CouplingEndpoint.surface("b", "bottom"),
        **{"law": LAW, "spacer": "nm_id", "spacer_material": "Ru",
           "spacer_thickness_m": 1e-9, "spacer_thickness_map": mapping, **kwargs},
    )


@pytest.mark.parametrize("interpolation", ["bilinear", "piecewise_constant"])
def test_snapshot_and_roundtrip(tmp_path, interpolation):
    mapping = thickness_map(interpolation)
    expected = deepcopy(mapping)
    coupling = declare(mapping)
    mapping["x_m"][0] = 123
    mapping["values_m"][0][0] = 0
    exported = coupling.to_ir()["parameters"]["binding"]["spacer"]
    assert exported["thickness_map"] == expected
    exported["thickness_map"]["values_m"].clear()
    assert coupling.to_ir()["parameters"]["binding"]["spacer"]["thickness_map"] == expected

    script = tmp_path / "mapped.py"
    script.write_text(
        MODEL + f'study.couplings.interlayer_exchange(a, b, surface_selector="auto_facing", '
        f'law={LAW!r}, spacer="nm_id", spacer_material="Ru", spacer_thickness_m=1e-9, '
        f'spacer_thickness_map={expected!r}, coupling_id="iec")\n'
    )
    loaded = load_problem_from_script(script, lightweight_assets=True)
    original = loaded.problem.to_ir(include_geometry_assets=False)
    assert original["couplings"][0]["parameters"]["binding"]["spacer"]["thickness_map"] == expected
    draft = export_builder_draft(loaded)
    scene = build_scene_document_from_builder(draft)
    rebuilt = build_builder_from_scene_document(scene)
    assert scene["couplings"] == rebuilt["couplings"] == draft["couplings"]
    direct = materialize_loaded_problem(scene, lightweight_assets=True).problem.to_ir(include_geometry_assets=False)
    assert direct["couplings"] == original["couplings"]
    recreated = tmp_path / "recreated.py"
    recreated.write_text(rewrite_loaded_problem_script(loaded)["rendered_source"])
    restored = load_problem_from_script(recreated, lightweight_assets=True).problem.to_ir(include_geometry_assets=False)
    for key in ("couplings", "physics_objects", "geometry"):
        assert restored[key] == original[key]


@pytest.mark.parametrize("patch", [
    {"version": "v2"}, {"interpolation": "nearest"}, {"extra": 0},
    {"x_m": [0]}, {"x_m": [0, 2e-15, 2e-9]}, {"x_m": [0, 1e-15, 2e-9]},
    {"x_m": [0, 2e-9, 1e-9]}, {"x_m": [False, 1e-9, 2e-9]},
    {"x_m": ["0", 1e-9, 2e-9]}, {"y_m": [0, float("inf")]},
    {"y_m": [float("nan"), 1e-9]}, {"values_m": [[6e-10], [8e-10, 1e-9, 1.2e-9]]},
    {"values_m": [[6e-10, 8e-10, 1e-9]]},
    {"values_m": [[True, 8e-10, 1e-9], [8e-10, 1e-9, 1.2e-9]]},
    {"values_m": [["6e-10", 8e-10, 1e-9], [8e-10, 1e-9, 1.2e-9]]},
    {"values_m": [[float("nan"), 8e-10, 1e-9], [8e-10, 1e-9, 1.2e-9]]},
    {"values_m": [[0, 8e-10, 1e-9], [8e-10, 1e-9, 1.2e-9]]},
    {"values_m": [[5e-10, 8e-10, 1e-9], [8e-10, 1e-9, 1.2e-9]]},
    {"values_m": [[6e-10, 8e-10, 1e-9], [8e-10, 1e-9, 1.3e-9]]},
])
def test_invalid_map(patch):
    with pytest.raises(ValueError):
        declare({**thickness_map(), **patch})


def test_table_endpoint_tolerance():
    mapping = thickness_map()
    mapping["values_m"][0][0] = 6e-10 * (1 - 64 * math.ulp(1.0))
    mapping["values_m"][1][2] = 1.2e-9 * (1 + 64 * math.ulp(1.0))
    declare(mapping)
    mapping["values_m"][0][0] = 6e-10 * (1 - 256 * math.ulp(1.0))
    with pytest.raises(ValueError, match="within"):
        declare(mapping)


@pytest.mark.parametrize("kwargs", [
    {"law": None, "J1": 1e-4}, {"J1": 0.0}, {"J2": 0.0},
    {"spacer": None}, {"spacer_material": "Ta"},
])
def test_map_requires_table_and_ru_spacer(kwargs):
    with pytest.raises(ValueError):
        declare(thickness_map(), **kwargs)


def test_class_and_legacy_paths():
    mapping = thickness_map()
    c = InterlayerExchangeCoupling("a", "b", law=LAW, spacer="nm_id",
                                  spacer_material="Ru", spacer_thickness_map=mapping)
    mapping["values_m"].clear()
    assert c.to_coupling().to_ir()["parameters"]["binding"]["spacer"]["thickness_map"] == thickness_map()
    assert c.to_ir() == c.to_coupling().to_ir()
    legacy = CouplingRegistry().interlayer_exchange("a", "b", surface_selector="auto_facing",
                                                    law=LAW, spacer="nm_id", spacer_material="Ru")
    assert "thickness_map" not in legacy.to_ir()["parameters"]["binding"]["spacer"]
    assert InterlayerExchangeCoupling("a", "b", 1e-4).to_ir()["J2"] == 0.0


def test_malformed_scene_cannot_drop_map():
    from fullmag.runtime.script_builder.direct_problem import _apply_coupling
    from fullmag.runtime.script_builder.domains.couplings_boundaries import _emit_coupling_statements

    def reject(raw):
        with pytest.raises(ValueError):
            _apply_coupling(None, raw, handles_by_id={}, handles_by_name={}, region_handles={})
        with pytest.raises(ValueError):
            _emit_coupling_statements([raw], magnet_vars={}, object_ids={})

    raw = declare(thickness_map()).to_ir()
    raw["parameters"]["binding"]["spacer"]["thickness_map"] = None
    reject(raw)

    for kind in ("interlayer_exchange", "rkky"):
        raw = declare(thickness_map()).to_ir()
        raw["kind"] = kind
        raw["parameters"] = {
            "kind": kind, "j1": 1e-4, "j2": 0.0,
            "binding": {**raw["parameters"]["binding"], "version": "constant_iec.v1",
                        "requested_kind": kind},
        }
        reject(raw)


def test_law_and_map_are_both_snapshotted():
    law, mapping = deepcopy(LAW), thickness_map()
    c = declare(mapping, law=law)
    law["points"][0]["d_m"] = 1.0
    mapping["values_m"][0][0] = 0.0
    assert c.to_ir()["parameters"]["law"] == LAW
    assert c.to_ir()["parameters"]["binding"]["spacer"]["thickness_map"] == thickness_map()


@pytest.mark.parametrize("patch", [
    {"interpolation": "piecewise_constant"},
    {"values_m": [[6e-10, 8e-10]]},
])
def test_interpolation_shape_is_not_inferred(patch):
    with pytest.raises(ValueError):
        declare({**thickness_map(), **patch})
