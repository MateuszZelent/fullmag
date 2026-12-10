from __future__ import annotations

import json
from types import SimpleNamespace

import numpy as np
import pytest

import fullmag as fm
from fullmag.meshing import _automatic_mesh as automatic_mesh
from fullmag.meshing._mesh_features import Feature
from fullmag.runtime import airbox_estimate
from fullmag.runtime import helper


def _pilot_mesh():
    return SimpleNamespace(
        nodes=np.asarray([
            [-1.0, -1.0, -1.0], [1.0, -1.0, -1.0],
            [-1.0, 1.0, -1.0], [-1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0], [1.0, 1.0, -1.0],
            [1.0, -1.0, 1.0], [-1.0, 1.0, 1.0],
        ]),
        n_elements=2,
        cell_nodes=np.asarray([0, 1, 2, 3, 4, 5, 6, 7]),
        element_markers=np.asarray([1, 1], dtype=np.uint32),
        cell_types=np.asarray(["tet4", "tet4"]),
    )


def test_pilot_estimate_reuses_the_extent_kernel_and_does_not_size_or_build_final_mesh(monkeypatch):
    geometry = fm.Box((2.0, 2.0, 2.0), name="cube_geom")
    pilot = _pilot_mesh()
    build_calls = []
    choices = []
    selected_bounds = (np.asarray([-3.0, -3.0, -3.0]), np.asarray([3.0, 3.0, 3.0]))
    choice_report = {
        "converged": True,
        "candidates": [{
            "selected": True,
            "roi_errors": {"body": {"estimated_rms_Apm": 1.5, "tolerance_Apm": 2.0}},
        }],
    }

    def build(universe, workflow):
        build_calls.append((dict(universe), workflow))
        return pilot, [{"geometry_name": "cube_geom", "marker": 1}], SimpleNamespace(degraded=False)

    def choose(reference, bounds, probes, **kwargs):
        choices.append((reference, bounds, probes, kwargs))
        return SimpleNamespace(bounds_m=selected_bounds, report=choice_report)

    gap = Feature((-0.5, 0.0, 0.0), (0.5, 0.0, 0.0), 0, 0.25, "air_gap")
    monkeypatch.setattr(automatic_mesh, "_discover", lambda *args, **kwargs: [gap])
    monkeypatch.setattr(automatic_mesh, "prepare_initial_magnetization", lambda spec, points, **kwargs: np.tile([0.0, 0.0, 1.0], (len(points), 1)))
    monkeypatch.setattr(automatic_mesh, "_body_sizes", lambda *args, **kwargs: pytest.fail("body sizing ran"))
    monkeypatch.setattr(automatic_mesh, "_size_for_normal", lambda *args, **kwargs: pytest.fail("local size estimation ran"))
    monkeypatch.setattr(automatic_mesh, "_air_field_sizes", lambda *args, **kwargs: pytest.fail("gradient sizing ran"))
    monkeypatch.setattr(automatic_mesh, "_local_descriptors", lambda *args, **kwargs: pytest.fail("local descriptors were built"))
    monkeypatch.setattr(automatic_mesh, "_select_grading", lambda *args, **kwargs: pytest.fail("grading ran"))
    monkeypatch.setattr("fullmag.meshing._airbox_extent.choose_airbox", choose)

    result = automatic_mesh.estimate_automatic_airbox(
        [geometry],
        SimpleNamespace(order=1, mesh=None, hmax=1.0),
        universe={"mode": "manual", "size": [100.0] * 3, "center": [50.0] * 3, "padding": [0.2] * 3},
        workflow={"automatic": {"body_object_ids": ["stale-body-id"]}},
        source_inputs={
            "boundary": "robin",
            "textures": {"cube_geom": {"spec": {"kind": "uniform"}, "transform": None, "bounds": None}},
        },
        materials={"cube_geom": {"Ms": 800_000.0, "Aex": 13e-12, "Ku1": 0.0}},
        object_ids={"cube_geom": "cube-id"},
        build=build,
    )

    assert len(build_calls) == 1
    assert len(choices) == 1
    np.testing.assert_array_equal(choices[0][2]["gaps"], [[0.0, 0.0, 0.0]])
    assert build_calls[0][0]["size"] == [4.0, 4.0, 4.0]
    assert build_calls[0][0]["center"] == [0.0, 0.0, 0.0]
    assert choices[0][3]["fixed_bounds_m"] is None
    assert choices[0][3]["boundary"] == "robin"
    assert choices[0][3]["field_atol"] == pytest.approx(300.0)
    assert choices[0][3]["field_rtol"] == pytest.approx(0.006)
    assert result == {
        "bounds_m": [[-3.0, -3.0, -3.0], [3.0, 3.0, 3.0]],
        "converged": True,
        "maximum_ratio": 0.75,
    }


@pytest.mark.parametrize(("wall_marker", "width", "curvature", "pilots"), [
    (None, 0.6, None, 1), (1, 1.0, None, 1), (1, 0.6, None, 2), (1, 0.6, 0.3, 1),
])
def test_mesh_proposal_rechecks_only_subcell_cavities_before_grading(
    monkeypatch, wall_marker, width, curvature, pilots,
):
    geometry = fm.Box((2.0, 2.0, 2.0), name="cube_geom")
    pilot = _pilot_mesh()
    pilot.element_markers[1] = 0
    settings = {
        "automatic": {"airbox": {}, "body_object_ids": ["cube-id"]},
        "mesh_options": {"optimize": "Netgen", "algorithm_3d": 10},
        "per_geometry": [{"geometry": "cube_geom", "optimize": "Gmsh"}],
    }
    builds = []
    boxes = []

    def build(box, workflow):
        boxes.append(box)
        builds.append(workflow)
        return pilot, [{"geometry_name": "cube_geom", "marker": 1}], SimpleNamespace(degraded=False)

    gap = Feature((-width / 2, 0, 0), (width / 2, 0, 0), 0, width / 4, "air_gap",
                  same_body_marker=wall_marker)
    layer = Feature((0, 0, 0), (0, 0, 0.3), 1, 0.1, "ferromagnet")
    monkeypatch.setattr(automatic_mesh, "_discover", lambda *args: [gap, layer])
    monkeypatch.setattr(automatic_mesh, "prepare_initial_magnetization",
                        lambda spec, points, **kwargs: np.tile([0.0, 0.0, 1.0], (len(points), 1)))
    monkeypatch.setattr(automatic_mesh, "_air_field_sizes", lambda *args: ([], {"probes": 1}))
    monkeypatch.setattr(automatic_mesh, "_body_sizes", lambda *args: ([], {}))
    monkeypatch.setattr(automatic_mesh, "_select_grading", lambda *args, **kwargs: pytest.fail("grading ran"))
    monkeypatch.setattr("fullmag.meshing._airbox_extent.choose_airbox", lambda *args, **kwargs: SimpleNamespace(
        bounds_m=([-3.0] * 3, [3.0] * 3),
        report={"converged": True, "candidates": [{"selected": True, "roi_errors": {
            "gaps": {"estimated_rms_Apm": 1.5, "tolerance_Apm": 2.0},
        }}]},
    ))
    universe = {} if curvature is None else {"airbox_curvature_factor": curvature}
    result = automatic_mesh.estimate_automatic_airbox(
        [geometry], SimpleNamespace(order=1, mesh=None, hmax=1.0), universe=universe, workflow=settings,
        source_inputs={"boundary": "robin", "textures": {
            "cube_geom": {"spec": {"kind": "uniform"}, "transform": None, "bounds": None},
        }},
        materials={"cube_geom": {"Ms": 800_000.0, "Aex": 13e-12, "Ku1": 0.0}},
        object_ids={"cube_geom": "cube-id"}, build=build, include_mesh_proposal=True,
    )
    assert len(builds) == pilots
    if pilots == 2:
        assert boxes[1]["airbox_curvature_factor"] == 0.6
    assert all(build["mesh_options"] == {"algorithm_3d": 10} for build in builds)
    assert "optimize" not in builds[0]["per_geometry"][0]
    assert settings["mesh_options"]["optimize"] == "Netgen"
    assert settings["per_geometry"][0]["optimize"] == "Gmsh"
    assert result["maximum_ratio"] == 0.75
    proposal = result["mesh_proposal"]
    assert proposal["growth_rates"] == list(automatic_mesh.GROWTH_PROFILES)
    assert proposal["minimum_gap_m"] == width and proposal["gap_cells"] == 4
    expected_target = 0.59 * width / 4 * (0.5 if wall_marker and width < 1.0 else 1.0)
    assert proposal["minimum_local_size_m"] == pytest.approx(expected_target)
    assert proposal["body_targets"] == [{
        "object_id": "cube-id", "maximum_element_size_m": 1.0,
        "minimum_local_size_m": pytest.approx(0.059), "refinement_count": 1,
    }]


def test_bore_normal_retains_its_full_length_but_localizes_the_curvature_limit():
    layer = Feature((0, 0, 0), (10, 0, 0), 2, 0.4, "ferromagnet")
    size = automatic_mesh._size_for_normal(layer, "film", confined=True)
    assert size.minimum_m[0] < 0 and size.maximum_m[0] > 10
    assert size.target_m == pytest.approx(0.59 * 0.4)
    np.testing.assert_allclose(size.maximum_m[1:], 1.5 * size.target_m + 0.65 * 3 * 0.4)
    gap = Feature((0, 0, 0), (2, 0, 0), 0, 0.5, "air_gap")
    bore = Feature((0, 0, 0), (2, 0, 0), 0, 0.5, "air_gap", same_body_marker=2)
    assert automatic_mesh._feature_namespace([bore, gap]) - automatic_mesh._feature_namespace([gap]) == {
        ("air_gap", 2),
    }


def test_distant_hole_in_the_same_body_cannot_replace_a_lost_cavity():
    def bore(x, z=0, marker=2):
        return Feature((x - 1, 0, z), (x + 1, 0, z), 0, 0.5, "air_gap", same_body_marker=marker)

    pilot = [bore(-4), bore(4)]
    observed = [bore(-4, z=0.3), bore(4, marker=1)]
    assert automatic_mesh._missing_cavity_markers(pilot, observed) == {2}
    observed.append(bore(4, z=0.4))
    assert not automatic_mesh._missing_cavity_markers(pilot, observed)


@pytest.mark.parametrize("fine_region", ["body", "air", "override"])
def test_estimate_rejects_excessive_pilot_before_calling_gmsh(fine_region):
    geometry = fm.Box((2e-6, 2e-6, 2e-6), name="cube_geom")
    workflow = {}
    if fine_region == "override":
        workflow["per_geometry"] = [{"geometry": "cube_geom", "maximum_element_size": 1e-11}]
    with pytest.raises(ValueError, match="airbox estimate pilot budget"):
        automatic_mesh.estimate_automatic_airbox(
            [geometry],
            SimpleNamespace(order=1, mesh=None, hmax=1e-11 if fine_region == "body" else 2e-7),
            universe={"airbox_hmax": 1e-11} if fine_region == "air" else {},
            workflow=workflow,
            source_inputs={"boundary": "robin"},
            materials={"cube_geom": {}},
            object_ids={"cube_geom": "cube-id"},
            build=lambda *args: pytest.fail("Gmsh was called for an excessive estimate"),
        )


def test_scene_entry_uses_safe_materializer_defaults_tolerances_and_ignores_manual_box(monkeypatch, tmp_path):
    original_scene = {
        "study": {
            "requested_backend": "auto",
            "universe_mesh": {"mode": "manual", "size": [10.0, 20.0, 30.0], "center": [1.0, 2.0, 3.0], "padding": [0.5] * 3},
        },
        "universe": {"size": [11.0] * 3, "center": [5.0] * 3},
        "objects": [],
    }
    observed = {}

    class Problem:
        def to_ir(self, **kwargs):
            observed["to_ir"] = kwargs
            return {"bounds_m": [[0.0] * 3, [1.0] * 3], "converged": False, "maximum_ratio": 1.2}

    def materialize(scene, **kwargs):
        observed["scene"] = scene
        observed["source_root"] = kwargs["source_root"]
        return SimpleNamespace(problem=Problem())

    monkeypatch.setattr(airbox_estimate, "materialize_loaded_problem", materialize)
    result = airbox_estimate.estimate_airbox_from_scene(original_scene, source_root=tmp_path)

    assert result == {"bounds_m": [[0.0] * 3, [1.0] * 3], "converged": False, "maximum_ratio": 1.2}
    assert observed["scene"]["study"]["automatic_mesh"] == {"airbox": {}}
    assert "size" not in observed["scene"]["study"]["universe_mesh"]
    assert "center" not in observed["scene"]["study"]["universe_mesh"]
    assert "size" not in observed["scene"]["universe"]
    assert "center" not in observed["scene"]["universe"]
    assert "automatic_mesh" not in original_scene["study"]
    assert original_scene["study"]["universe_mesh"]["size"] == [10.0, 20.0, 30.0]
    assert observed["source_root"] == tmp_path
    assert observed["to_ir"]["_airbox_estimate_only"] is True


def test_scene_entry_preserves_active_airbox_tolerances_and_rejects_non_fem_intent(monkeypatch):
    scene = {"study": {"requested_backend": "auto", "automatic_mesh": {"airbox": {"field_atol": 2000.0, "field_rtol": 0.01}}}}
    observed = {}

    class Problem:
        def to_ir(self, **kwargs):
            return {"bounds_m": [[0.0] * 3, [1.0] * 3], "converged": True, "maximum_ratio": None}

    monkeypatch.setattr(airbox_estimate, "materialize_loaded_problem", lambda doc, **kwargs: (observed.update(scene=doc) or SimpleNamespace(problem=Problem())))
    airbox_estimate.estimate_airbox_from_scene(scene)
    assert observed["scene"]["study"]["automatic_mesh"]["airbox"] == {"field_atol": 2000.0, "field_rtol": 0.01}

    with pytest.raises(ValueError, match="FEM"):
        airbox_estimate.estimate_airbox_from_scene({"study": {"requested_backend": "fdm"}})


def test_helper_estimate_airbox_writes_only_json_and_uses_code_three_for_rejection(monkeypatch, tmp_path, capsys):
    scene_path = tmp_path / "scene.json"
    scene_path.write_text(json.dumps({"study": {}}), encoding="utf-8")
    expected = {"bounds_m": [[0.0] * 3, [1.0] * 3], "converged": True, "maximum_ratio": None}
    asset_root = tmp_path / "script-directory"
    asset_root.mkdir()

    def estimate(scene, *, source_root, include_mesh_proposal):
        assert not include_mesh_proposal
        assert source_root == asset_root
        return expected

    monkeypatch.setattr(airbox_estimate, "estimate_airbox_from_scene", estimate)
    assert helper.main([
        "estimate-airbox", "--scene-json", str(scene_path),
        "--asset-source-root", str(asset_root),
    ]) == 0
    captured = capsys.readouterr()
    assert captured.out == json.dumps(expected) + "\n"

    def reject(*args, **kwargs):
        raise ValueError("unsupported physical boundary")

    monkeypatch.setattr(airbox_estimate, "estimate_airbox_from_scene", reject)
    assert helper.main(["estimate-airbox", "--scene-json", str(scene_path)]) == 3
    captured = capsys.readouterr()
    assert json.loads(captured.out) == {"message": "unsupported physical boundary"}
