"""Regression tests for the bounded automatic FEM grading search."""

from types import SimpleNamespace

import numpy as np
import pytest

from fullmag.meshing import _automatic_mesh as auto
from fullmag.meshing import _field_mesh_size as indicators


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
