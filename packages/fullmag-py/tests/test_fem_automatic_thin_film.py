"""Regression for a finite isolated CoFeB film prepared with both automatics."""
import math

import numpy as np
import pytest

import fullmag as fm
from fullmag.meshing import asset_pipeline
from fullmag.meshing._gmsh_airbox import _MIXED_SHARED_GMSH_VERSION


NM = 1e-9


def _cofeb(*, size_nm=(2300., 700., 1.7), min_xy_nm=6., auto_air=True, device="cpu", force=False, layers=None, max_xy_nm=14.):
    fm.reset()
    study = fm.study("cofeb_thin_film_auto")
    study.engine("fem")
    study.device(device, precision="double")
    if auto_air:
        study.universe(mode="auto")
    else:
        study.universe(mode="manual", size=(330 * NM, 170 * NM, 100 * NM))
    study.universe.mesh(
        maximum_element_size=450 * NM,
        minimum_element_size=80 * NM if force and auto_air else None,
        growth_rate=1.08 if force and auto_air else 2.2,
        grading="geometric",
    )
    film = study.geometry(
        fm.Box(size=tuple(length * NM for length in size_nm)), name="cofeb", object_id="cofeb",
    )
    film.Ms = 521e3
    film.Aex = 15e-12
    film.Ku1 = 164_814.
    film.alpha = .045
    film.anisU = (0., 0., 1.)
    film.m = fm.init.UniformMagnetization((0., 1., 0.))
    film.mesh.thin_film(
        minimum_element_size=min_xy_nm * NM,
        maximum_element_size=max_xy_nm * NM,
        interface_maximum_element_size=14 * NM,
        layers=layers if layers is not None else (7 if force else 1), order=1, topology="tetrahedral",
    )
    film.mesh.auto(True, force=force)
    study.exchange()
    study.demag(realization="poisson_robin")
    if auto_air:
        study.airbox.auto(True, force=force, field_atol=1000., field_rtol=.02)
    study.stages.add_relax(dt=1e-15, max_steps=1, stage_id="thin_film_probe")
    return study.to_problem()


def test_cofeb_dimensions_only_uses_rectangular_source_without_a_mesh(monkeypatch):
    def no_mesh(*args, **kwargs):
        pytest.fail("Dimension-only estimation must not generate a mesh for a uniform film")

    monkeypatch.setattr(asset_pipeline, "realize_fem_domain_mesh_asset_from_components_with_report", no_mesh)
    problem = _cofeb(min_xy_nm=14.)
    try:
        result = problem.to_ir(include_geometry_assets=True, _airbox_estimate_only=True)
    finally:
        fm.reset()
    assert result["converged"]
    assert result["maximum_ratio"] < 1.
    np.testing.assert_allclose(np.ptp(result["bounds_m"], axis=0)/NM, (2875., 1275., 576.7))


def test_cofeb_automatic_xy_target_respects_explicit_minimum_before_meshing(monkeypatch):
    def no_mesh(*args, **kwargs):
        pytest.fail("Resolve the in-plane floor before generating the pilot")

    monkeypatch.setattr(asset_pipeline, "realize_fem_domain_mesh_asset_from_components_with_report", no_mesh)
    problem = _cofeb(min_xy_nm=14.)
    try:
        with pytest.raises(ValueError, match="thin-film in-plane mesh floor conflict"):
            problem.to_ir(include_geometry_assets=True)
    finally:
        fm.reset()


def test_mesh_estimate_screens_requested_thin_film_layers_before_gmsh(monkeypatch):
    def no_mesh(*args, **kwargs):
        pytest.fail("The layered pilot exceeds its nominal cell budget before Gmsh starts")

    monkeypatch.setattr(asset_pipeline, "realize_fem_domain_mesh_asset_from_components_with_report", no_mesh)
    problem = _cofeb(size_nm=(230., 70., 1.7), layers=10000)
    try:
        with pytest.raises(ValueError, match="airbox estimate pilot budget was exceeded"):
            problem.to_ir(include_geometry_assets=True, _airbox_estimate_only=True, _airbox_mesh_proposal=True)
    finally:
        fm.reset()


@pytest.mark.parametrize("estimate", [False, True])
def test_forced_layered_pilot_padding_uses_recomputed_body_size(monkeypatch, estimate):
    class PilotObserved(Exception):
        pass

    def observe_pilot(*args, study_universe, mesh_workflow, **kwargs):
        # The 230 nm film has a newly selected XY target below 10 nm and 46 nm far air.
        np.testing.assert_allclose(np.asarray(study_universe["size"]) / NM, [299., 139., 70.7])
        assert mesh_workflow["mesh_options"]["through_thickness_elements"] == 3
        raise PilotObserved

    monkeypatch.setattr(asset_pipeline, "realize_fem_domain_mesh_asset_from_components_with_report", observe_pilot)
    problem = _cofeb(size_nm=(230., 70., 1.7), min_xy_nm=14., max_xy_nm=100000., force=True, layers=10000)
    try:
        with pytest.raises(PilotObserved):
            problem.to_ir(include_geometry_assets=True, _airbox_estimate_only=estimate, _airbox_mesh_proposal=estimate)
    finally:
        fm.reset()


@pytest.mark.parametrize("size_nm", [(1.7, 70., 230.), (230., 1.7, 70.)])
@pytest.mark.parametrize("estimate", [False, True])
def test_automatic_thin_film_requires_the_recognized_layer_normal(size_nm, estimate, monkeypatch):
    def no_mesh(*args, **kwargs):
        pytest.fail("A perpendicular layer normal must be rejected before starting Gmsh")

    monkeypatch.setattr(asset_pipeline, "realize_fem_domain_mesh_asset_from_components_with_report", no_mesh)
    problem = _cofeb(size_nm=size_nm)
    try:
        with pytest.raises(ValueError, match="requires the film thickness along z"):
            problem.to_ir(include_geometry_assets=True, _airbox_estimate_only=estimate)
    finally:
        fm.reset()


@pytest.mark.parametrize("force,min_xy_nm", [(False, 6.), (True, 14.)])
def test_small_layered_box_prepare_keeps_three_thickness_intervals(monkeypatch, force, min_xy_nm):
    gmsh = pytest.importorskip("gmsh")
    if gmsh.__version__ != _MIXED_SHARED_GMSH_VERSION:
        pytest.skip(f"Requires qualified Gmsh {_MIXED_SHARED_GMSH_VERSION}")
    monkeypatch.setenv("FULLMAG_FEM_MESH_CACHE_DIR", "")
    problem = _cofeb(
        size_nm=(230., 70., 1.7), min_xy_nm=min_xy_nm, auto_air=False, device="gpu", force=force,
    )
    try:
        ir = problem.to_ir(include_geometry_assets=True)
    finally:
        fm.reset()
    asset = ir["geometry_assets"]["fem_domain_mesh_asset"]
    report = asset["build_report"]
    auto = next(op["details"] for op in report["operation_statuses"] if op["kind"] == "automatic_mesh")
    assert report["build_mode"] == "single_geometry_geo_layered_box"
    assert auto["thin_film"]["through_thickness_elements"] == 3
    assert math.isclose(auto["thin_film"]["in_plane_maximum_element_size_m"], 9.378167215027252e-9)
    assert auto["status"] == "measured"
    assert auto["extent"] is None
    assert auto["force"] == {"airbox": False, "body_object_ids": ["cofeb"] if force else []}
    assert auto["effective_settings"]["bodies"]["cofeb"]["minimum_element_size"] == (
        None if force else min_xy_nm * NM
    )
    assert auto["geometry"]["feature_count"] == 9
    assert auto["geometry"]["passed_features"] == 9
    assert auto["geometry"]["maximum_normalized_chord"] <= 1.+1e-8

    mesh = asset["mesh"]
    tetrahedra = np.asarray(mesh["cells"]["nodes"]).reshape(-1, 4)
    magnetic = np.asarray(mesh["element_markers"]) != 0
    z_nm = np.asarray(mesh["nodes"])[tetrahedra[magnetic], 2] / NM
    planes_nm = np.linspace(-0.85, 0.85, 4)
    distances = np.abs(z_nm[..., None] - planes_nm)
    assert distances.min(axis=-1).max() < 1e-6
    np.testing.assert_array_equal(np.unique(distances.argmin(axis=-1)), np.arange(4))
    assert np.ptp(z_nm, axis=1).max() <= 1.7 / 3. + 1e-6


@pytest.mark.parametrize("force,min_xy_nm", [(False, 6.), (True, 14.)])
def test_layered_preview_reports_disabled_curvature_and_resolved_in_plane_target(monkeypatch, force, min_xy_nm):
    gmsh = pytest.importorskip("gmsh")
    if gmsh.__version__ != _MIXED_SHARED_GMSH_VERSION:
        pytest.skip(f"Requires qualified Gmsh {_MIXED_SHARED_GMSH_VERSION}")
    monkeypatch.setenv("FULLMAG_FEM_MESH_CACHE_DIR", "")
    problem = _cofeb(size_nm=(230., 70., 1.7), min_xy_nm=min_xy_nm, force=force)
    try:
        estimate = problem.to_ir(
            include_geometry_assets=True, _airbox_estimate_only=True, _airbox_mesh_proposal=True,
        )
    finally:
        fm.reset()
    proposal = estimate["mesh_proposal"]
    assert proposal["curvature_factor"] == 0.0
    assert proposal["growth_rates"] == ([2.2, 1.5, 1.3, 1.15] if force else [2.2])
    if force:
        assert math.isclose(proposal["far_element_size_m"], 46.0 * NM)
    assert proposal["layer_cells"] == 3
    assert math.isclose(proposal["body_targets"][0]["maximum_element_size_m"], 9.378167215027252e-9)
