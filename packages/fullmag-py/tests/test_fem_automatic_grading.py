"""Regression tests for the bounded automatic FEM grading search."""

import os
from types import SimpleNamespace

import numpy as np
import pytest

from fullmag.meshing import _automatic_mesh as auto
from fullmag.meshing import _field_mesh_size as indicators
from fullmag.meshing._magnetostatic_reference import MagnetostaticReference
from fullmag.runtime.loader import load_problem_from_script


def mesh_with_air_pair(extra=False):
    # Only the first two tetrahedra share an air/air face. The third cell
    # has a much longer edge on the other side of a material interface.
    nodes = np.array([
        [0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1],
        [0, 0, -2], [0, -10, 0], [-1, 0, 0],
    ], dtype=float)
    cells = np.array([[0, 1, 2, 3], [0, 2, 1, 4], [0, 1, 3, 5], [0, 3, 2, 6]])
    count = 4 if extra else 3
    return SimpleNamespace(
        nodes=nodes[:count+3], n_nodes=count+3, n_elements=count,
        cell_nodes=cells[:count].ravel(), cell_offsets=np.arange(count+1) * 4,
        element_markers=np.array([0, 0, 1, 1])[:count], cell_types=np.full(count, "tet4"),
    )


def test_growth_uses_full_air_faces_and_longest_edges():
    measured = indicators.air_neighbor_growth(mesh_with_air_pair())
    assert measured["pairs"] == 1
    assert measured["p95"] == pytest.approx(np.sqrt(5 / 2))
    assert measured["maximum"] == measured["p95"]


def test_default_compares_profiles_and_manual_hint_is_binding():
    assert auto._growth_rates({}, automatic_air=True) == (1.50, 1.30, 1.15)
    authored = {"airbox_growth_rate": 1.24}
    assert auto._growth_rates(authored, automatic_air=True) == (1.24,)
    assert auto._growth_rates({}, automatic_air=False) == (None,)


def search(schedule, *, budget=None, rates=(1.50, 1.30, 1.15)):
    """Supply measured geometry and field outcomes while counting real P2 DOF."""
    seen = []

    def build(growth, sizes):
        seen.append((growth, tuple(sizes)))
        extra, failed, ratio = schedule[growth][len(sizes)]
        mesh = mesh_with_air_pair(extra)
        mesh.outcome = failed, ratio
        return mesh, [{"marker": 1}], {"rate": growth}

    def assess(mesh, refinement):
        failed, ratio = mesh.outcome
        geometry = {
            "failed_features": failed, "missing_scopes": [], "pass": failed == 0,
            "feature_count": 12, "maximum_normalized_chord": 1.04 if failed else 0.9,
        }
        corrections = [refinement] if failed or ratio > 1.0 else []
        return geometry, {"maximum_ratio": ratio}, corrections

    best, history = auto._select_grading([], rates=rates, budget=budget, build=build, assess=assess)
    return best, history, seen


@pytest.mark.parametrize("cheaper", [1.30, 1.50])
def test_lowest_cost_pass_wins_and_owns_published_provenance(cheaper):
    schedule = {g: [(g != cheaper, 0, 0.9 if g == cheaper else 0.1)] for g in (1.30, 1.50)}
    best, history, seen = search(schedule)
    assert seen == [(1.50, ()), (1.30, ())]
    assert best.mesh_report == {"rate": cheaper}
    assert history[best.attempt - 1]["growth_rate"] == cheaper
    assert history[best.attempt - 1]["potential_dofs"] == indicators.potential_dofs(best.mesh)
    assert history[best.attempt - 1]["magnetic_p1_dofs"] == 12


def test_local_corrections_stay_with_profile_and_both_gates_must_pass_together():
    best, history, seen = search({
        1.50: [(False, 1, 0.9), (False, 0, 1.3), (False, 0, 1.01)],
        1.30: [(True, 0, 1.0)],
    })
    assert seen == [(1.50, ()), (1.50, (0,)), (1.50, (0, 1)), (1.30, ())]
    assert best.attempt == 4
    assert history[3]["status"] == "passed"
    assert all(row["status"] == "refinement_required" for row in history[:3])


def test_rescue_profile_and_unresolved_fixed_hint():
    failed = [(False, 0, 1.01)] * 3
    best, history, _ = search({1.50: failed, 1.30: failed, 1.15: [(True, 0, 0.97)]})
    assert history[best.attempt - 1]["growth_rate"] == 1.15
    fixed, history, _ = search({1.24: failed}, rates=(1.24,))
    assert history[fixed.attempt - 1]["status"] == "refinement_required"
    assert len(history) == 3


def test_over_budget_trial_cannot_displace_an_affordable_one():
    limit = indicators.potential_dofs(mesh_with_air_pair())
    for expensive in (1.50, 1.30):
        schedule = {g: [(g == expensive, 0, 0.5)] for g in (1.50, 1.30)}
        best, history, _ = search(schedule, budget=limit)
        assert history[best.attempt - 1]["growth_rate"] != expensive
        assert {row["status"] for row in history} == {"budget_exceeded", "passed"}
    with pytest.raises(ValueError, match="above the requested budget"):
        search({g: [(True, 0, 0.1)] for g in (1.50, 1.30)}, budget=limit)


def test_local_growth_respects_magnetic_owner_and_airbox_separately():
    sizes = [auto.LocalSize(name, np.zeros(3), np.ones(3), 0.1, "test")
             for name in (auto.AIR_OWNER, "layer_geom")]
    workflow = {"per_geometry": [{"geometry": "layer-id", "maximum_element_growth_rate": 1.18}]}
    fields = auto._local_descriptors(
        sizes, {"airbox_growth_rate": 1.5}, workflow, 1.0, {"layer-id": "layer_geom"},
    )
    assert [field["params"]["GrowthRate"] for field in fields] == [1.5, 1.18]


def test_later_correction_blocked_by_floor_keeps_an_earlier_pass():
    def build(growth, sizes):
        auto._local_descriptors(sizes, {"airbox_hmin": 0.2}, {}, 1.0, {})
        return mesh_with_air_pair(extra=growth == 1.3), [], {}

    def assess(mesh, refinement):
        ratio = 1.2 if mesh.n_elements == 4 else 0.8
        field = {"maximum_ratio": ratio}
        geometry = {
            "pass": True, "failed_features": 0, "missing_scopes": [],
            "feature_count": 12, "maximum_normalized_chord": 0.8,
        }
        adjustment = auto.LocalSize(auto.AIR_OWNER, np.zeros(3), np.ones(3), 0.1, "test")
        return geometry, field, [adjustment] if ratio > 1 else []

    best, history = auto._select_grading(
        [], rates=(1.50, 1.30, 1.15), budget=None, build=build, assess=assess,
    )
    assert best.attempt == 1
    assert history[-1]["status"] == "floor_conflict"
    assert "minimum" in history[-1]["reason"]


def test_infeasible_initial_floor_is_an_error():
    size = auto.LocalSize(auto.AIR_OWNER, np.zeros(3), np.ones(3), 0.1, "test")
    with pytest.raises(ValueError, match="automatic mesh floor conflict"):
        auto._local_descriptors([size], {"airbox_hmin": 0.2}, {}, 1.0, {})


@pytest.mark.skipif(os.environ.get("FULLMAG_RUN_GMSH_TESTS") == "0", reason="Gmsh regression disabled")
def test_potential_cap_does_not_coarsen_boundary_estimator(tmp_path, monkeypatch):
    pytest.importorskip("gmsh")

    # A zero reference isolates spacing from the field-dependent box search.
    def zero_field(self, points_m, quadrature=None):
        return np.zeros(len(points_m)), np.zeros((len(points_m), 3))

    monkeypatch.setattr(MagnetostaticReference, "sample", zero_field)
    monkeypatch.setenv("FULLMAG_FEM_MESH_CACHE_DIR", str(tmp_path / "cache"))
    script = tmp_path / "small_budget.py"
    script.write_text("""import fullmag as fm
study = fm.study("small_budget")
study.engine("fem")
study.device("cpu", precision="double")
study.universe(mode="auto")
body = study.geometry(fm.Box((8e-9, 8e-9, 8e-9)), name="cube")
body.Ms = 800e3
body.Aex = 13e-12
body.m = fm.texture.uniform(1, 0, 0)
body.mesh(hmax=4e-9)
study.demag(realization="poisson_robin")
study.airbox.auto(True, field_atol=3000.0, field_rtol=0.04, max_dofs=20000)
study.stages.add_relax(stage_id="prepare", algorithm="projected_gradient_bb", max_steps=1)
""")
    problem = load_problem_from_script(script, lightweight_assets=True).problem
    ir = problem.to_ir(include_geometry_assets=True)
    report = ir["problem_meta"]["runtime_metadata"]["automatic_mesh_result"]
    chosen = report["attempts"][report["selected_attempt"] - 1]
    first_box = report["extent"]["candidates"][0]
    assert not first_box["spacing_adapted_to_budget"]
    assert chosen["potential_dofs"] <= report["max_potential_dofs"] == 20_000
    assert first_box["fine_dofs"] > report["max_potential_dofs"]
    settings = report["effective_settings"]
    air = settings["airbox"]
    assert air["airbox_growth_rate"] == chosen["growth_rate"]
    assert air["airbox_hmax"] == report["far_element_size_m"] == 4e-9
    assert air["airbox_hmin"] is None
    assert air["airbox_grading"] == "geometric"
    assert air["airbox_curvature_factor"] == 0.15
    assert air["gap_cells"] == 4
    assert settings["bodies"] == {}
    assert settings["algorithm_3d"] == 10
    assert settings["optimize"] == "Relocate3D" and settings["optimize_iterations"] == 2


def test_local_settings_are_owner_scoped_and_only_count_realized_fields():
    def field(owner, h, source, status="applied"):
        return {
            "kind": "ComponentRestrictedGradedBox", "status": status, "source": source,
            "params": {"GeometryName": owner, "VIn": h, "TransitionDistance": 10 * h},
        }

    report = SimpleNamespace(
        effective_airbox_target=SimpleNamespace(hmax=6e-9, hmin=None),
        effective_per_object_targets={"film_geom": SimpleNamespace(hmax=3e-9)},
        algorithm_3d_effective=10,
        operation_statuses=[],
        size_fields_realized=[
            field(auto.AIR_OWNER, 0.8e-9, "air_gap"),
            field(auto.AIR_OWNER, 0.7e-9, "field"),
            field("film_geom", 0.9e-9, "ferromagnet"),
            field("film_geom", 0.4e-9, "texture", "skipped"),
        ],
    )
    universe = {"padding": [1e-9] * 3, "airbox_growth_rate": 1.5, "airbox_hmax": 6e-9}
    workflow = {"per_geometry": [
        {"geometry": "stable-id", "minimum_element_size": 0.5e-9, "maximum_element_growth_rate": 1.2},
    ]}
    from fullmag import Box

    settings = auto._effective_settings(
        report, [Box((4e-9, 4e-9, 3e-9))], universe, workflow, {"film_geom": "stable-id"}, {"film_geom"},
    )
    air = settings["airbox"]
    assert air["refinement_count"] == 2
    assert air["refinements_by_source"] == {"field": 1, "air_gap": 1}
    assert air["minimum_local_size_m"] == 0.7e-9
    assert air["maximum_transition_distance_m"] == 8e-9
    layer = settings["bodies"]["stable-id"]
    assert layer["geometry_name"] == "film_geom"
    assert layer["maximum_element_growth_rate"] == 1.2
    assert layer["minimum_element_size"] == 0.5e-9
    assert layer["minimum_local_size_m"] == 0.9e-9
    assert layer["refinements_by_source"] == {"ferromagnet": 1}
    assert layer["layer_cells"] == 3
