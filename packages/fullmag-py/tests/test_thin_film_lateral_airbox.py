"""TDD tests for R-13: thin_film_tetrahedral lateral + vertical airbox support.

Verifies that isolated finite Box thin films with lateral airbox padding
(ox > sx, oy > sy, oz > sz) mesh through the exact-layer GEO tetrahedral path
both with and without component-scoped size fields, preserving exact z-layer
planes inside the magnetic film and building a clean graded lateral + vertical
airbox shell without exploding DOF count.
"""

from __future__ import annotations

import importlib.util
import json
import math

import numpy as np
import pytest

import fullmag as fm
from fullmag.meshing._gmsh_swept import (
    THIN_FILM_SCOPED_LAYER_PARTITION_UNSUPPORTED,
    _SCOPED_LAYER_PLANE_PROOF_KEY,
    _coincident_ring_airbox_bounds,
    _supports_scoped_layer_partitioned_box,
    generate_swept_tetrahedral_box_airbox_mesh,
)
from fullmag.meshing._gmsh_types import (
    MIXED_SHARED_GMSH_VERSION,
    AirboxOptions,
    MeshOptions,
)
from fullmag.meshing.asset_pipeline import (
    PerObjectMeshRecipe,
    realize_fem_domain_mesh_asset_from_components_with_report,
)


def _qualified_gmsh_available() -> bool:
    if importlib.util.find_spec("gmsh") is None:
        return False
    import gmsh

    return str(getattr(gmsh, "__version__", "")) == MIXED_SHARED_GMSH_VERSION


def _tet_volumes(nodes: np.ndarray, elements: np.ndarray) -> np.ndarray:
    coords = nodes[elements]
    return np.linalg.det(coords[:, 1:, :] - coords[:, :1, :]) / 6.0


def _assert_conformal_interface_and_exact_z_planes(
    mesh,
    *,
    mag_marker: int,
    z_bottom: float,
    z_top: float,
    n_layers: int,
    interface_marker: int = 10,
) -> tuple[np.ndarray, np.ndarray]:
    nodes = np.asarray(mesh.nodes, dtype=np.float64)
    elements = np.asarray(mesh.elements, dtype=np.int32)
    markers = np.asarray(mesh.element_markers, dtype=np.int32)

    assert set(mesh.cell_types.tolist()) == {"tet4"}
    assert set(mesh.facet_types.tolist()) == {"tri3"}

    mesh.validate_strict(require_positive_orientation=True)
    vols = _tet_volumes(nodes, elements)
    assert np.all(vols > 0.0), f"non-positive tet volume found: min={vols.min()}"

    mag_mask = markers == mag_marker
    air_mask = ~mag_mask
    assert np.any(mag_mask)
    assert np.any(air_mask)

    mag_elems = elements[mag_mask]
    air_elems = elements[air_mask]
    mag_nodes = np.unique(mag_elems.reshape(-1))

    # Exact z-layer planes in the magnetic body
    expected_planes = np.linspace(z_bottom, z_top, n_layers + 1, dtype=np.float64)
    tol = max(1e-15, 1e-6 * (z_top - z_bottom))
    mag_z = nodes[mag_nodes, 2]
    min_dist = np.min(np.abs(mag_z[:, None] - expected_planes[None, :]), axis=1)
    assert np.all(min_dist <= tol), f"max z-plane deviation {min_dist.max():.3e}"
    for plane in expected_planes:
        assert np.count_nonzero(np.abs(mag_z - plane) <= tol) > 0

    cell_z = nodes[mag_elems, 2]
    for interior_plane in expected_planes[1:-1]:
        crosses = (np.min(cell_z, axis=1) < interior_plane - tol) & (
            np.max(cell_z, axis=1) > interior_plane + tol
        )
        assert not np.any(crosses), f"magnetic tet crosses z={interior_plane}"

    centroid_z = np.mean(cell_z, axis=1)
    for lo, hi in zip(expected_planes[:-1], expected_planes[1:], strict=True):
        assert np.any((centroid_z >= lo - tol) & (centroid_z <= hi + tol))

    # Conformal magnetic-air interface: every outer magnetic face is shared by air
    mag_face_counts: dict[tuple[int, int, int], int] = {}
    for tet in mag_elems:
        a, b, c, d = (int(tet[0]), int(tet[1]), int(tet[2]), int(tet[3]))
        for tri in ((a, b, c), (a, b, d), (a, c, d), (b, c, d)):
            key = tuple(sorted(tri))
            mag_face_counts[key] = mag_face_counts.get(key, 0) + 1
    mag_boundary_faces = {key for key, count in mag_face_counts.items() if count == 1}
    air_faces: set[tuple[int, int, int]] = set()
    for tet in air_elems:
        a, b, c, d = (int(tet[0]), int(tet[1]), int(tet[2]), int(tet[3]))
        for tri in ((a, b, c), (a, b, d), (a, c, d), (b, c, d)):
            air_faces.add(tuple(sorted(tri)))
    assert mag_boundary_faces.issubset(air_faces), (
        f"{len(mag_boundary_faces - air_faces)} magnetic boundary faces not matched in air"
    )
    iface_faces = {
        tuple(sorted(int(v) for v in face))
        for face, marker in zip(mesh.boundary_faces, mesh.boundary_markers)
        if int(marker) == interface_marker
    }
    assert iface_faces == mag_boundary_faces

    return mag_elems, air_elems


def test_supports_scoped_layer_partitioned_box_admits_lateral_airbox_and_keeps_guards() -> None:
    box = fm.Box(1600e-9, 800e-9, 1.7e-9, name="cofeb_film")

    # Exact-cell periodic bbox still supported and coincident
    exact_airbox = AirboxOptions(
        size=(1600e-9, 800e-9, 400e-9),
        center=(0.0, 0.0, 0.0),
        grading_mode="geometric",
    )
    assert _coincident_ring_airbox_bounds(box, exact_airbox) is not None
    assert _supports_scoped_layer_partitioned_box(box, airbox=exact_airbox)

    # Centered lateral + vertical padded bbox is supported for Box (while not coincident)
    padded_airbox = AirboxOptions(
        size=(2600e-9, 1800e-9, 400e-9),
        center=(0.0, 0.0, 0.0),
        grading_mode="geometric",
    )
    assert _coincident_ring_airbox_bounds(box, padded_airbox) is None
    assert _supports_scoped_layer_partitioned_box(box, airbox=padded_airbox)

    # Shifted lateral + vertical padded bbox strictly containing the Box is supported
    shifted_airbox = AirboxOptions(
        size=(2800e-9, 2000e-9, 400e-9),
        center=(100e-9, -50e-9, 10e-9),
        grading_mode="geometric",
    )
    assert _supports_scoped_layer_partitioned_box(box, airbox=shifted_airbox)

    # Linear grading, sphere airbox, or non-containing airbox must stay rejected
    linear_airbox = AirboxOptions(
        size=(2600e-9, 1800e-9, 400e-9),
        center=(0.0, 0.0, 0.0),
        grading_mode="linear",
    )
    assert not _supports_scoped_layer_partitioned_box(box, airbox=linear_airbox)

    sphere_airbox = AirboxOptions(shape="sphere", padding_factor=2.0, grading_mode="geometric")
    assert not _supports_scoped_layer_partitioned_box(box, airbox=sphere_airbox)

    too_small_airbox = AirboxOptions(
        size=(1500e-9, 1800e-9, 400e-9),
        center=(0.0, 0.0, 0.0),
        grading_mode="geometric",
    )
    assert not _supports_scoped_layer_partitioned_box(box, airbox=too_small_airbox)

    # Ring geometry continues to require exact-cell coincident bounds
    ring = fm.Difference(
        base=fm.Box(100e-9, 100e-9, 10e-9, name="ring_box"),
        tool=fm.Cylinder(radius=20e-9, height=10e-9, name="ring_hole"),
        name="antidot_ring",
    )
    ring_padded = AirboxOptions(
        size=(200e-9, 200e-9, 100e-9),
        center=(0.0, 0.0, 0.0),
        grading_mode="geometric",
    )
    assert not _supports_scoped_layer_partitioned_box(ring, airbox=ring_padded)


@pytest.mark.skipif(
    not _qualified_gmsh_available(),
    reason=f"requires the qualified Gmsh {MIXED_SHARED_GMSH_VERSION}",
)
@pytest.mark.parametrize("n_layers", [1, 2])
def test_thin_film_scoped_fields_with_lateral_airbox_preserves_exact_z_layers_and_grading(
    n_layers: int,
) -> None:
    sx, sy, sz = 120e-9, 80e-9, 10e-9
    ox, oy, oz = 280e-9, 240e-9, 140e-9
    body = fm.Box(sx, sy, sz, name="finite_film")

    mesh_workflow = {
        "mesh_options": {
            "mesh_strategy": "thin_film_tetrahedral",
            "through_thickness_elements": n_layers,
            "compute_quality": False,
            "per_element_quality": False,
            "size_fields": [
                {
                    "kind": "ComponentVolumeConstant",
                    "params": {
                        "GeometryName": "finite_film",
                        "VIn": 12e-9,
                        "VOut": 1.0e22,
                    },
                },
                {
                    "kind": "ComponentRestrictedGradedCylinder",
                    "params": {
                        "GeometryName": "finite_film",
                        "VIn": 5e-9,
                        "VOut": 12e-9,
                        "TransitionDistance": 8e-9,
                        "Radius": 18e-9,
                        "Height": sz,
                        "Center": [0.0, 0.0, 0.0],
                    },
                },
            ],
        },
        "per_geometry": [{"geometry": "finite_film", "hmax": 12e-9}],
    }
    study_universe = {
        "mode": "manual",
        "size": [ox, oy, oz],
        "center": [0.0, 0.0, 0.0],
        "airbox_hmax": 45e-9,
        "airbox_hmin": 12e-9,
        "airbox_growth_rate": 1.4,
        "airbox_grading": "geometric",
    }

    mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
        geometries=[body],
        hints=fm.FEM(order=1, hmax=12e-9),
        study_universe=study_universe,
        per_object_recipes={"finite_film": PerObjectMeshRecipe(hmax=12e-9, hmin=4e-9)},
        mesh_workflow=mesh_workflow,
    )

    assert report.build_mode == "single_geometry_geo_layered_box"
    assert report.degraded is False
    assert report.fallbacks_triggered == []
    thin_film = next(
        status
        for status in report.operation_statuses
        if status.kind == "thin_film" and status.scope == "finite_film"
    )
    assert thin_film.status == "applied"
    assert thin_film.actual_method == "geo_layer_partitioned_tetrahedral"
    assert thin_film.details["layer_planes_realized"] is True
    assert thin_film.details["layer_plane_verification"] == "verified"
    assert thin_film.details["resolved_layer_partitions"] == n_layers

    # Private proof token must never leak into serialized report or metadata
    assert _SCOPED_LAYER_PLANE_PROOF_KEY not in json.dumps(report.to_dict(), allow_nan=False)
    assert _SCOPED_LAYER_PLANE_PROOF_KEY not in json.dumps(mesh_workflow, allow_nan=False)

    mag_marker = next(
        int(entry["marker"])
        for entry in region_markers
        if entry.get("geometry_name") == "finite_film"
    )
    mag_elems, air_elems = _assert_conformal_interface_and_exact_z_planes(
        mesh,
        mag_marker=mag_marker,
        z_bottom=-0.5 * sz,
        z_top=0.5 * sz,
        n_layers=n_layers,
    )

    nodes = np.asarray(mesh.nodes, dtype=np.float64)
    # Verify magnetic volume matches Box volume
    mag_vol = float(np.sum(_tet_volumes(nodes, mag_elems)))
    assert math.isclose(mag_vol, sx * sy * sz, rel_tol=1e-6)

    # Verify air shell surrounds ALL 6 faces (both lateral and vertical padding)
    air_centroids = np.mean(nodes[air_elems], axis=1)
    assert np.any(air_centroids[:, 0] < -0.5 * sx)
    assert np.any(air_centroids[:, 0] > 0.5 * sx)
    assert np.any(air_centroids[:, 1] < -0.5 * sy)
    assert np.any(air_centroids[:, 1] > 0.5 * sy)
    assert np.any(air_centroids[:, 2] < -0.5 * sz)
    assert np.any(air_centroids[:, 2] > 0.5 * sz)

    # Verify graded lateral+vertical airbox coarsens away from the film
    edge_pairs = ((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3))
    air_coords = nodes[air_elems]
    air_median_edge = np.median(
        np.stack(
            [np.linalg.norm(air_coords[:, u] - air_coords[:, v], axis=1) for u, v in edge_pairs],
            axis=1,
        ),
        axis=1,
    )
    dx = np.maximum(np.abs(air_centroids[:, 0]) - 0.5 * sx, 0.0)
    dy = np.maximum(np.abs(air_centroids[:, 1]) - 0.5 * sy, 0.0)
    dz = np.maximum(np.abs(air_centroids[:, 2]) - 0.5 * sz, 0.0)
    dist = np.sqrt(dx * dx + dy * dy + dz * dz)
    near_air = dist <= 15e-9
    far_air = dist >= 45e-9
    assert np.any(near_air) and np.any(far_air)
    assert float(np.median(air_median_edge[far_air])) > 1.3 * float(
        np.median(air_median_edge[near_air])
    )


@pytest.mark.skipif(
    not _qualified_gmsh_available(),
    reason=f"requires the qualified Gmsh {MIXED_SHARED_GMSH_VERSION}",
)
def test_cofeb_1600x800x1p7nm_finite_rectangle_lateral_airbox_meshes_cleanly() -> None:
    """§9 CoFeB 1600x800x1.7 nm finite rectangle with lateral+vertical airbox.

    Verifies 1 z-layer at h_xy=8 nm (tractable for CPU MUMPS & 16 GiB GPU cuDSS)
    and compares against a coarser h_xy=16 nm 2-layer mesh, asserting valid
    topology, exact z-layer planes, positive volumes, and bounded DOF count.
    """
    sx, sy, sz = 1600e-9, 800e-9, 1.7e-9
    ox, oy, oz = 2600e-9, 1800e-9, 400e-9
    cofeb = fm.Box(sx, sy, sz, name="cofeb")

    def build_cofeb_mesh(h_xy: float, n_layers: int):
        mesh_workflow = {
            "mesh_options": {
                "mesh_strategy": "thin_film_tetrahedral",
                "through_thickness_elements": n_layers,
                "compute_quality": False,
                "per_element_quality": False,
                "size_fields": [
                    {
                        "kind": "ComponentVolumeConstant",
                        "params": {
                            "GeometryName": "cofeb",
                            "VIn": h_xy,
                            "VOut": 1.0e22,
                        },
                    }
                ],
            },
            "per_geometry": [{"geometry": "cofeb", "hmax": h_xy}],
        }
        study_universe = {
            "mode": "manual",
            "size": [ox, oy, oz],
            "center": [0.0, 0.0, 0.0],
            "airbox_hmax": 120e-9,
            "airbox_hmin": h_xy,
            "airbox_growth_rate": 1.35,
            "airbox_grading": "geometric",
        }
        return realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[cofeb],
            hints=fm.FEM(order=1, hmax=h_xy),
            study_universe=study_universe,
            mesh_workflow=mesh_workflow,
        )

    # Tractable 1-layer mesh at h_xy = 8 nm (< l_ex = 9.38 nm)
    mesh_8nm, markers_8nm, report_8nm = build_cofeb_mesh(h_xy=8e-9, n_layers=1)
    assert report_8nm.build_mode == "single_geometry_geo_layered_box"
    assert report_8nm.degraded is False
    mag_marker_8 = next(
        int(entry["marker"]) for entry in markers_8nm if entry.get("geometry_name") == "cofeb"
    )
    mag_elems_8, air_elems_8 = _assert_conformal_interface_and_exact_z_planes(
        mesh_8nm,
        mag_marker=mag_marker_8,
        z_bottom=-0.5 * sz,
        z_top=0.5 * sz,
        n_layers=1,
    )
    mag_nodes_8 = int(np.unique(mag_elems_8).size)
    air_only_nodes_8 = int(mesh_8nm.n_nodes - mag_nodes_8)
    assert 25_000 <= mag_nodes_8 <= 70_000
    # Graded airbox must not explode total DOF count
    assert mesh_8nm.n_nodes <= 120_000
    assert air_only_nodes_8 < mag_nodes_8
    nodes_8 = np.asarray(mesh_8nm.nodes, dtype=np.float64)
    assert math.isclose(
        float(np.sum(_tet_volumes(nodes_8, mag_elems_8))),
        sx * sy * sz,
        rel_tol=1e-6,
    )
    # Verify outer airbox bounds cover the full 2600x1800x400 nm envelope
    np.testing.assert_allclose(nodes_8.min(axis=0), [-ox / 2, -oy / 2, -oz / 2], rtol=0, atol=1e-12)
    np.testing.assert_allclose(nodes_8.max(axis=0), [ox / 2, oy / 2, oz / 2], rtol=0, atol=1e-12)

    # Coarser 2-layer mesh at h_xy = 16 nm: fewer nodes, exact 2 z-layers
    mesh_16nm_2l, markers_16nm_2l, report_16nm_2l = build_cofeb_mesh(h_xy=16e-9, n_layers=2)
    assert report_16nm_2l.build_mode == "single_geometry_geo_layered_box"
    mag_marker_16 = next(
        int(entry["marker"]) for entry in markers_16nm_2l if entry.get("geometry_name") == "cofeb"
    )
    mag_elems_16, _air_elems_16 = _assert_conformal_interface_and_exact_z_planes(
        mesh_16nm_2l,
        mag_marker=mag_marker_16,
        z_bottom=-0.5 * sz,
        z_top=0.5 * sz,
        n_layers=2,
    )
    assert mesh_16nm_2l.n_nodes < mesh_8nm.n_nodes
    assert math.isclose(
        float(np.sum(_tet_volumes(np.asarray(mesh_16nm_2l.nodes, dtype=np.float64), mag_elems_16))),
        sx * sy * sz,
        rel_tol=1e-6,
    )


def test_scoped_linear_airbox_remains_fail_closed() -> None:
    box = fm.Box(100e-9, 80e-9, 10e-9, name="linear_film")
    with pytest.raises(ValueError, match=THIN_FILM_SCOPED_LAYER_PARTITION_UNSUPPORTED):
        realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[box],
            hints=fm.FEM(order=1, hmax=10e-9),
            study_universe={
                "mode": "manual",
                "size": [200e-9, 180e-9, 80e-9],
                "center": [0.0, 0.0, 0.0],
                "airbox_grading": "linear",
            },
            mesh_workflow={
                "mesh_options": {
                    "mesh_strategy": "thin_film_tetrahedral",
                    "through_thickness_elements": 1,
                    "size_fields": [
                        {
                            "kind": "ComponentVolumeConstant",
                            "params": {"GeometryName": "linear_film", "VIn": 10e-9},
                        }
                    ],
                }
            },
        )


@pytest.mark.skipif(
    not _qualified_gmsh_available(),
    reason=f"requires the qualified Gmsh {MIXED_SHARED_GMSH_VERSION}",
)
def test_unscoped_shifted_lateral_airbox_box_meshes_through_layered_route() -> None:
    sx, sy, sz = 100e-9, 60e-9, 6e-9
    box = fm.Box(sx, sy, sz, name="shifted_film")
    mesh, markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
        geometries=[box],
        hints=fm.FEM(order=1, hmax=12e-9),
        study_universe={
            "mode": "manual",
            "size": [240e-9, 180e-9, 90e-9],
            "center": [20e-9, -10e-9, 5e-9],
            "airbox_hmax": 40e-9,
            "airbox_growth_rate": 1.4,
            "airbox_grading": "geometric",
        },
        mesh_workflow={
            "mesh_options": {
                "mesh_strategy": "thin_film_tetrahedral",
                "through_thickness_elements": 2,
                "compute_quality": False,
                "per_element_quality": False,
            }
        },
    )
    assert report.build_mode == "single_geometry_geo_layered_box"
    assert report.degraded is False
    mag_marker = next(
        int(entry["marker"]) for entry in markers if entry.get("geometry_name") == "shifted_film"
    )
    mag_elems, _air_elems = _assert_conformal_interface_and_exact_z_planes(
        mesh,
        mag_marker=mag_marker,
        z_bottom=-0.5 * sz,
        z_top=0.5 * sz,
        n_layers=2,
    )
    assert math.isclose(
        float(np.sum(_tet_volumes(np.asarray(mesh.nodes, dtype=np.float64), mag_elems))),
        sx * sy * sz,
        rel_tol=1e-6,
    )


@pytest.mark.skipif(
    not _qualified_gmsh_available(),
    reason=f"requires the qualified Gmsh {MIXED_SHARED_GMSH_VERSION}",
)
def test_sp4_study_builder_thin_film_lateral_airbox_with_quality_and_no_airbox_hmin() -> None:
    """End-to-end SP4 StudyBuilder regression: 1600x800x1.7 nm CoFeB in 3.2x2.4x1.6 um airbox.

    Exercises `universe.mesh` without `minimum_element_size`, default
    `compute_quality=True`, `film.mesh.thin_film(...)` scoped fields, and
    `study.save('spectrum', fourier_projection=...)` without triggering
    `MeshQualityUnavailableError` from HXT air slivers.
    """
    sx, sy, sz = 1.6e-6, 0.8e-6, 1.7e-9
    ox, oy, oz = 3.2e-6, 2.4e-6, 1.6e-6
    fm.reset()
    try:
        study = fm.study("sp4_cofeb_study_builder_regression")
        study.engine("fem")
        study.device("cpu", precision="double")
        study.universe(
            mode="manual",
            size=(ox, oy, oz),
            center=(0.0, 0.0, 0.0),
            padding=(0.0, 0.0, 0.0),
        )
        study.universe.mesh(
            maximum_element_size=100e-9,
            growth_rate=1.5,
            grading="geometric",
        )
        film = study.geometry(fm.Box(size=(sx, sy, sz), name="cofeb_sp4"), name="cofeb_sp4")
        film.Ms = 521e3
        film.Aex = 15e-12
        film.Ku1 = 161950.0
        film.anisU = (0.0, 0.0, 1.0)
        film.alpha = 1.0
        film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
        film.mesh.thin_film(
            minimum_element_size=0.85e-9,
            maximum_element_size=16.0e-9,
            interface_maximum_element_size=16.0e-9,
            edge_maximum_element_size=16.0e-9,
            corner_maximum_element_size=16.0e-9,
            layers=2,
            order=1,
            topology="tetrahedral",
        )
        study.b_ext(
            0.025 * math.sin(math.radians(88.0)),
            0.0,
            0.025 * math.cos(math.radians(88.0)),
        )
        study.exchange()
        study.demag(realization="poisson_robin")
        study.solver(gamma=1.7595e11 * 4.0 * math.pi * 1.0e-7)
        study.save(
            "spectrum",
            fourier_projection=fm.FourierProjection.line(
                direction=(1.0, 0.0, 0.0),
                k_min=0.0,
                k_max=3.0e7,
                count=61,
            ),
        )
        study.stages.add_relax(dt=1e-15, max_steps=8, tolT=1e-6)
        study.stages.add_eigenmodes(
            count=32,
            target="frequency_window",
            frequency_min=0.1e9,
            frequency_max=10.0e9,
            operator="full_2x2",
            include_demag=True,
            equilibrium_source="relax",
            normalization="unit_l2",
            damping_policy="ignore",
            k_vector=(0.0, 0.0, 0.0),
            bc="free",
            magnetostatic_bc="open_airbox_k0",
        )
        problem = study.to_problem()
        mesh, markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
            geometries=[magnet.geometry for magnet in problem.magnets],
            hints=problem.discretization.fem,
            study_universe=problem.runtime_metadata.get("study_universe"),
            mesh_workflow=problem.runtime_metadata.get("mesh_workflow"),
        )
    finally:
        fm.reset()

    assert report.build_mode == "single_geometry_geo_layered_box"
    assert report.degraded is False
    assert report.fallbacks_triggered == []
    assert mesh.quality is not None
    mag_marker = next(
        int(entry["marker"]) for entry in markers if entry.get("geometry_name") == "cofeb_sp4_geom"
    )
    mag_elems, _air_elems = _assert_conformal_interface_and_exact_z_planes(
        mesh,
        mag_marker=mag_marker,
        z_bottom=-0.5 * sz,
        z_top=0.5 * sz,
        n_layers=2,
    )
    assert math.isclose(
        float(np.sum(_tet_volumes(np.asarray(mesh.nodes, dtype=np.float64), mag_elems))),
        sx * sy * sz,
        rel_tol=1e-6,
    )
