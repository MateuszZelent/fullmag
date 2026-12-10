from __future__ import annotations

import json
from types import SimpleNamespace

import numpy as np

from fullmag.meshing._mesh_features import (
    Feature,
    _Surface,
    _curvature_limited_size,
    _surface_curvature_radii,
    discover_features,
    measure_features,
    retrace_same_body_clearances,
)


def make_grid_mesh(
    x_values: list[float], *, u_shape: bool = True, body_gap_plug: bool = False
) -> SimpleNamespace:
    """Conforming Freudenthal Tet4 mesh around a U-shaped marker-1 body."""
    y_values = [-0.5, 0.0, 1.0, 2.0, 3.0, 3.5]
    z_values = [-0.5, 0.0, 1.0, 1.5]
    nx, ny, nz = len(x_values) - 1, len(y_values) - 1, len(z_values) - 1
    nodes = np.asarray(
        [(x, y, z) for z in z_values for y in y_values for x in x_values],
        dtype=np.float64,
    )

    def node_id(i: int, j: int, k: int) -> int:
        return k * (ny + 1) * (nx + 1) + j * (nx + 1) + i

    cells: list[tuple[int, int, int, int]] = []
    markers: list[int] = []
    # The six Freudenthal simplices share every grid-face triangulation.
    permutations = (
        (0, 1, 2), (0, 2, 1), (1, 0, 2),
        (1, 2, 0), (2, 0, 1), (2, 1, 0),
    )
    for k in range(nz):
        for j in range(ny):
            for i in range(nx):
                low = np.asarray((i, j, k), dtype=np.int64)
                body = False
                if u_shape:
                    cx = (x_values[i] + x_values[i + 1]) / 2.0
                    cy = (y_values[j] + y_values[j + 1]) / 2.0
                    body = (
                        (0.0 <= cx <= 1.0)
                        or (1.2 <= cx <= 2.2)
                        or (0.0 <= cy <= 1.0 and 0.0 <= cx <= 2.2)
                        or (body_gap_plug and 1.05 <= cx <= 1.15 and 2.0 <= cy <= 3.0)
                    )
                else:
                    cx = (x_values[i] + x_values[i + 1]) / 2.0
                    cy = (y_values[j] + y_values[j + 1]) / 2.0
                    cz = (z_values[k] + z_values[k + 1]) / 2.0
                    body = 0.0 <= cx <= 1.0 and 0.0 <= cy <= 3.0 and 0.0 <= cz <= 1.0
                marker = 1 if body else 0
                for permutation in permutations:
                    p0 = low
                    p1 = p0.copy()
                    p1[permutation[0]] += 1
                    p2 = p1.copy()
                    p2[permutation[1]] += 1
                    p3 = low + 1
                    cells.append((
                        node_id(*p0), node_id(*p1), node_id(*p2), node_id(*p3)
                    ))
                    markers.append(marker)
    cells_array = np.asarray(cells, dtype=np.int32)
    return SimpleNamespace(
        nodes=nodes,
        cell_types=np.full(len(cells_array), "tet4", dtype="U4"),
        cell_offsets=np.arange(0, len(cells_array) * 4 + 1, 4, dtype=np.int64),
        cell_nodes=cells_array.reshape(-1),
        element_markers=np.asarray(markers, dtype=np.uint32),
    )


def test_air_gap_discovery_finds_opposed_walls_inside_one_concave_body():
    mesh = make_grid_mesh([-0.5, 0.0, 1.0, 1.2, 2.2, 2.7])

    features = discover_features(mesh, air=True, bodies={1}, max_probes=4096)

    gaps = [feature for feature in features if feature.kind == "air_gap"]
    assert gaps
    assert all(feature.marker == 0 for feature in gaps)
    assert all(feature.same_body_marker == 1 for feature in gaps)
    assert all(np.isclose(feature.target_element_size_m, 0.05) for feature in gaps)
    assert any(
        np.isclose(abs(feature.end_m[0] - feature.start_m[0]), 0.2)
        and np.isclose(feature.start_m[1], feature.end_m[1])
        and feature.start_m[1] > 1.0
        for feature in gaps
    )


def test_convex_body_does_not_pair_smooth_adjacent_surface_triangles():
    mesh = make_grid_mesh([-0.5, 0.0, 1.0, 1.5], u_shape=False)

    features = discover_features(mesh, air=True, bodies={1}, max_probes=4096)

    assert features == []


def test_ferromagnetic_features_measure_first_exit_and_remain_marker_scoped():
    mesh = make_grid_mesh([-0.5, 0.0, 1.0, 1.2, 2.2, 2.7])

    features = discover_features(mesh, air=False, bodies={1}, max_probes=4096)

    ferro = [feature for feature in features if feature.kind == "ferromagnet"]
    assert ferro
    assert all(feature.marker == 1 for feature in ferro)
    assert all(feature.target_element_size_m > 0.0 for feature in ferro)
    assert any(np.isclose(feature.target_element_size_m, 1.0 / 3.0) for feature in ferro)


def test_measure_reports_actual_tet_chords_coverage_and_per_feature_failure():
    coarse = make_grid_mesh([-0.5, 0.0, 1.0, 1.2, 2.2, 2.7])
    feature = discover_features(coarse, air=True, bodies={1}, max_probes=4096)
    feature = next(
        item for item in feature
        if np.isclose(abs(item.end_m[0] - item.start_m[0]), 0.2)
        and item.start_m[1] > 1.0
    )
    fine_x = [
        -0.5, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0,
        1.05, 1.10, 1.15, 1.2,
        1.2 + 1.0 / 3.0, 1.2 + 2.0 / 3.0, 2.2, 2.7,
    ]
    fine = make_grid_mesh(fine_x)

    coarse_report = measure_features(coarse, [feature])
    fine_report = measure_features(fine, [feature])

    bad = coarse_report["features"][0]
    good = fine_report["features"][0]
    assert bad["pass"] is False
    assert bad["maximum_normalized_chord"] > 1.0
    assert good["pass"] is True
    assert good["distinct_tetrahedra"] >= 4
    assert good["coverage_fraction"] >= 1.0 - 1e-10
    assert good["coverage_deficit_m"] == 0.0
    assert good["internal_gap_m"] == 0.0
    assert good["maximum_normalized_chord"] <= 1.0 + 1e-8
    assert good["cell_lengths_m"]
    json.dumps(fine_report, allow_nan=False)


def test_measure_requires_the_feature_material_marker():
    mesh = make_grid_mesh([-0.5, 0.0, 1.0, 1.2, 2.2, 2.7])
    feature = Feature(
        start_m=(0.2, 0.5, 0.5),
        end_m=(0.8, 0.5, 0.5),
        marker=0,
        target_element_size_m=0.15,
        kind="air_gap",
    )

    report = measure_features(mesh, [feature])

    measured = report["features"][0]
    assert measured["distinct_tetrahedra"] == 0
    assert measured["coverage_fraction"] == 0.0
    assert measured["coverage_deficit_m"] == measured["feature_length_m"]
    assert measured["pass"] is False


def test_measure_allows_only_bounded_endpoint_deficits():
    x_values = [
        -0.5, 0.0, 1.0, 1.05, 1.10, 1.15, 1.2, 2.2, 2.7,
    ]
    mesh = make_grid_mesh(x_values)
    feature = Feature(
        start_m=(1.0 - 1e-6, 2.5, 0.5),
        end_m=(1.2 + 1e-6, 2.5, 0.5),
        marker=0,
        target_element_size_m=0.05,
        kind="air_gap",
    )

    report = measure_features(mesh, [feature], geometry_tolerance_m=3e-6)
    measured = report["features"][0]

    assert measured["coverage_deficit_m"] <= 2.1e-6
    assert measured["coverage_allowance_m"] == 3e-6
    assert measured["pass"] is True


def test_measure_rejects_internal_material_gap_even_with_endpoint_allowance():
    x_values = [
        -0.5, 0.0, 1.0, 1.05, 1.10, 1.15, 1.2, 2.2, 2.7,
    ]
    mesh = make_grid_mesh(x_values, body_gap_plug=True)
    feature = Feature(
        start_m=(1.0, 2.5, 0.5),
        end_m=(1.2, 2.5, 0.5),
        marker=0,
        target_element_size_m=0.05,
        kind="air_gap",
    )

    measured = measure_features(mesh, [feature], geometry_tolerance_m=1e-2)["features"][0]

    assert measured["coverage_deficit_m"] == 0.0
    assert measured["internal_gap_m"] > 0.0
    assert measured["pass"] is False


def test_probe_budget_is_global_bounded_and_deterministic():
    mesh = make_grid_mesh(
        [-0.5, 0.0, 0.5, 1.0, 1.2, 1.7, 2.2, 2.7],
    )
    markers = np.asarray(mesh.element_markers, dtype=np.uint32).copy()
    cell_nodes = np.asarray(mesh.cell_nodes, dtype=np.int64).reshape(-1, 4)
    centroids = np.asarray(mesh.nodes)[cell_nodes].mean(axis=1)
    markers[(markers == 1) & (centroids[:, 0] > 1.2)] = 2
    mesh.element_markers = markers

    first = discover_features(mesh, air=False, bodies={1, 2}, max_probes=5)
    second = discover_features(mesh, air=False, bodies={1, 2}, max_probes=5)

    assert len(first) <= 5
    assert first == second
    assert {feature.marker for feature in first} == {1, 2}


def test_smooth_facet_curvature_tightens_size_with_bounded_sagitta_estimate():
    bend = np.tan(0.2)
    first_triangle = np.asarray(((0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)))
    second_triangle = np.asarray(((0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, bend)))
    first = _Surface((0, 1, 2), 1, first_triangle, np.asarray((0.0, 0.0, 1.0)))
    second_normal = np.asarray((0.0, -bend, 1.0))
    second_normal /= np.linalg.norm(second_normal)
    second = _Surface((0, 1, 3), 1, second_triangle, second_normal)

    radii = _surface_curvature_radii([first, second], span=10.0)
    limited = _curvature_limited_size(base_size=1.0, radius=float(radii[0]), span=10.0)

    assert 0.0 < radii[0] < 10.0
    assert np.isclose(radii[0], radii[1])
    assert 0.0 < limited < 1.0
    assert _curvature_limited_size(1.0, float("inf"), 10.0) == 1.0

def make_perforated_block(x_values, holes, *, scale=1.0, foreign_wall=False):
    """One film (marker 1) with rectangular through-holes between y=1 and y=2."""
    mesh = make_grid_mesh(x_values)
    cells = mesh.cell_nodes.reshape(-1, 4)
    x, y, z = mesh.nodes[cells].mean(axis=1).T
    body = (x > 0) & (x < 3) & (y > 0) & (y < 3) & (z > 0) & (z < 1)
    for lower, upper in holes:
        body &= ~((x > lower) & (x < upper) & (y > 1) & (y < 2))
    mesh.element_markers[:] = body
    if foreign_wall:
        mesh.element_markers[body & (x >= 1.9)] = 2
    mesh.nodes *= scale
    mesh.n_elements = len(cells)
    return mesh


def test_retrace_distinguishes_two_bores_on_one_body_and_detects_a_foreign_wall():
    x = [-0.5, 0, 0.8, 1.2, 1.7, 1.9, 3, 3.5]
    holes = [(0.8, 1.2), (1.7, 1.9)]
    for scale in (1.0, 1e-9):
        pilot = make_perforated_block(x, holes, scale=scale)
        measured = discover_features(pilot, air=True, bodies={1}, max_probes=96)
        wide, narrow = [
            next(f for f in measured if np.isclose(abs(f.end_m[0] - f.start_m[0]) / scale, width))
            for width in (0.4, 0.2)
        ]
        for candidate in (
            make_perforated_block(x, holes[:1], scale=scale),
            make_perforated_block(x, holes, scale=scale, foreign_wall=True),
        ):
            recovered, missing = retrace_same_body_clearances(candidate, [wide, narrow])
            assert missing == [narrow]
            assert len(recovered) == 1
            np.testing.assert_allclose(np.asarray(recovered[0].start_m) / scale,
                                       np.asarray(wide.start_m) / scale, atol=1e-7)


def test_retrace_recovers_a_real_bore_missed_by_the_remeshed_global_probe_budget():
    x = [-0.5, 0, 0.8, 1.2, 1.7, 1.9, 3, 3.5]
    holes = [(0.8, 1.2), (1.7, 1.9)]
    pilot = make_perforated_block(x, holes)
    original = discover_features(pilot, air=True, bodies={1}, max_probes=96)
    narrow = next(f for f in original if np.isclose(abs(f.end_m[0] - f.start_m[0]), 0.2))
    fine_x = sorted(set(x + [
        p for a, b in ((0.01, 0.79), (1.21, 1.69), (1.91, 2.99)) for p in np.linspace(a, b, 59)
    ]))
    candidate = make_perforated_block(fine_x, holes)
    sampled = discover_features(candidate, air=True, bodies={1}, max_probes=96)
    assert not any(np.isclose(abs(f.end_m[0] - f.start_m[0]), 0.2) for f in sampled)
    found, missing = retrace_same_body_clearances(candidate, [narrow])
    assert not missing and len(found) == 1
    assert np.isclose(4 * found[0].target_element_size_m, 0.2)
    # This air channel is too coarse for automatic sizing, but its walls exist.
    assert not measure_features(candidate, found)["pass"]


def test_retrace_updates_the_actual_walls_after_a_change_in_faceting():
    x = [-0.5, 0, 0.8, 1.2, 1.67, 1.7, 1.9, 1.93, 3, 3.5]
    pilot = make_perforated_block(x, [(1.7, 1.9)])
    narrow = next(f for f in discover_features(pilot, air=True, bodies={1}, max_probes=96)
                  if np.isclose(abs(f.end_m[0] - f.start_m[0]), 0.2))
    adjusted = make_perforated_block(x, [(1.67, 1.93)])
    recovered, missing = retrace_same_body_clearances(adjusted, [narrow])
    assert not missing and len(recovered) == 1
    assert np.isclose(4 * recovered[0].target_element_size_m, 0.26)

def test_body_automatic_sizing_checks_bores_without_refining_or_measuring_manual_air():
    from unittest import TestCase
    from unittest.mock import patch

    import fullmag as fm
    from fullmag.meshing import _automatic_mesh as auto

    x = [-0.5, 0, 0.8, 1.2, 1.7, 1.9, 3, 3.5]
    pilot = make_perforated_block(x, [(0.8, 1.2), (1.7, 1.9)])
    lost_narrow = make_perforated_block(x, [(0.8, 1.2)])
    rows = [{"geometry_name": "film_geom", "marker": 1}]
    geom = fm.Box((3, 3, 1), name="film_geom")

    def prepare(build, curvature):
        return auto.realize_automatic_mesh(
            [geom], SimpleNamespace(order=1, mesh=None, hmax=0.6),
            universe={"airbox_curvature_factor": curvature},
            workflow={"automatic": {"body_object_ids": ["film"]}},
            source_inputs={"boundary": "robin", "textures": {"film_geom": {
                "spec": {"kind": "uniform"}, "transform": None, "bounds": None,
            }}},
            materials={"film_geom": {"Ms": 800000.0, "Aex": 0.0, "Ku1": 0.0}},
            object_ids={"film_geom": "film"}, build=build,
        )

    pilots = iter((pilot, lost_narrow))
    with TestCase().assertRaisesRegex(ValueError, "lost a sampled same-body clearance on marker 1"):
        prepare(lambda *args: (next(pilots), rows, SimpleNamespace(degraded=False)), None)

    class GradingChecked(Exception):
        pass

    def check_candidates(initial_sizes, *, assess, **kwargs):
        assert initial_sizes and all(size.owner == "film_geom" for size in initial_sizes)
        for mesh, expect_missing in ((pilot, False), (lost_narrow, True)):
            measured, field, corrections = assess(mesh, 0)
            assert bool(measured["missing_clearances"]) is expect_missing
            if expect_missing:
                assert not measured["pass"]
                assert all(1.69 < row["start_m"][0] < 1.91 for row in measured["missing_clearances"])
            assert all(row["kind"] == "ferromagnet" for row in measured["features"])
            assert field is None and all(size.owner == "film_geom" for size in corrections)
        raise GradingChecked

    with patch.object(auto, "_select_grading", check_candidates), patch.object(auto, "_body_sizes", return_value=([], {})):
        with TestCase().assertRaises(GradingChecked):
            prepare(lambda *args: (pilot, rows, SimpleNamespace(degraded=False)), 0.3)


def test_confined_bore_sizing_preserves_radius_for_a_rotated_magnetic_normal():
    from fullmag.meshing._automatic_mesh import _local_descriptors, _size_for_normal

    length = 100.0
    target = 0.4
    direction = np.array([1.0, 1.0, 0.0]) / np.sqrt(2.0)

    def descriptor(endpoint):
        feature = Feature((0.0, 0.0, 0.0), tuple(endpoint), 2, target, "ferromagnet")
        size = _size_for_normal(feature, "film", confined=True)
        return _local_descriptors([size], {"airbox_growth_rate": 1.5}, {}, 12.0, {})[0]

    axial = descriptor([length, 0.0, 0.0])
    rotated = descriptor(length * direction)
    assert axial["kind"] == rotated["kind"] == "ComponentRestrictedGradedCylinder"
    straight_params, rotated_params = axial["params"], rotated["params"]
    np.testing.assert_allclose(rotated_params["Axis"], direction)
    np.testing.assert_allclose(rotated_params["Center"], 0.5 * length * direction)
    expected_size = 0.59 * target
    expected_radius = 1.5 * expected_size + 0.65 * 3 * target
    assert np.isclose(straight_params["Radius"], expected_radius)
    assert np.isclose(rotated_params["Radius"], expected_radius)
    assert np.isclose(rotated_params["Height"], length + 3 * expected_size)
    assert rotated_params["GrowthRate"] == 1.5
