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
