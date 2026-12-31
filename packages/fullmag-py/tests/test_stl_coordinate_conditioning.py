"""SI preservation across internal STL coordinate conditioning."""
from unittest.mock import Mock

import numpy as np
import pytest

from fullmag.meshing import _gmsh_airbox, _gmsh_generators as generators
from fullmag.meshing._gmsh_types import AirboxOptions, MeshData, MeshOptions, MeshQualityReport


def test_known_component_size_fields_can_use_micrometre_work_coordinates():
    options = MeshOptions(size_fields=[{
        "kind": "ComponentVolumeConstant", "params": {"GeometryName": "body", "VIn": 32e-9}
    }])
    assert generators._stl_work_coordinate_scale(options) == 1e6
    assert options.size_fields[0]["params"]["VIn"] == 32e-9


def test_air_grading_uses_the_study_target_in_stl_work_coordinates(monkeypatch):
    options = MeshOptions(_airbox_body_sizes=(("body", 16e-9),))
    grading = Mock(return_value=1)
    monkeypatch.setattr(_gmsh_airbox, "_add_airbox_grading_field", grading)
    for scale in (1.0, generators._stl_work_coordinate_scale(options)):
        hmax = 64e-9 * scale
        _gmsh_airbox._add_airbox_geo_grading_field(
            Mock(), AirboxOptions(), hmax, h_outer=hmax,
            body_surf_tags=[1], component_surface_groups={"body": [1]},
            component_volume_groups=None, mesh_options=options, hscale=scale,
            bounds=((-0.5,) * 3, (0.5,) * 3), airbox_bounds=((-1.,) * 3, (1.,) * 3),
        )
        assert grading.call_args.kwargs["h_inner"] == 16e-9 * scale


def test_air_grading_uses_the_file_units_of_an_imported_body(monkeypatch, tmp_path):
    gmsh = pytest.importorskip("gmsh")

    class Stop(Exception):
        pass

    cad, stl = tmp_path / "nm.step", tmp_path / "nm.stl"
    gmsh.initialize()
    try:
        gmsh.option.setNumber("General.Terminal", 0)
        gmsh.model.occ.addBox(-32, -16, -8, 64, 32, 16)
        gmsh.model.occ.synchronize()
        gmsh.write(str(cad))
        gmsh.model.mesh.generate(2)
        gmsh.write(str(stl))
    finally:
        gmsh.finalize()
    shell = {"kind": "InterfaceShellThreshold",
             "params": {"GeometryName": "body", "SizeMin": 8e-9}}
    for source in (cad, stl):
        # Stop at the grading call. The mesh itself is not needed.
        grading = Mock(side_effect=Stop)
        monkeypatch.setattr(_gmsh_airbox, "_add_airbox_grading_field", grading)
        with pytest.raises(Stop):
            generators.generate_mesh_from_file(
                source, hmax=64e-9, scale=1e-9, geometry_name="body",
                airbox=AirboxOptions(padding_factor=3.0),
                options=MeshOptions(size_fields=[shell], algorithm_3d=1),
            )
        assert grading.call_args.kwargs["h_inner"] == pytest.approx(8.0)


def test_uninterpreted_field_expressions_keep_their_existing_coordinate_frame():
    for field in ({"kind": "MathEval", "params": {"F": "x+1e-6"}},
                  {"kind": "ComponentRestrictedMathEval", "params": {"GeometryName": "body", "F": "x+1e-6"}},
                  {"kind": "UnknownField", "params": {}}):
        assert generators._stl_work_coordinate_scale(MeshOptions(size_fields=[field])) == 1.0



def test_optional_selectors_and_feature_controls_keep_their_si_frame():
    options = [
        MeshOptions(size_from_curvature=12),
        MeshOptions(curvature_factor=.2),
        MeshOptions(narrow_regions=3),
        MeshOptions(narrow_region_resolution=.5),
        MeshOptions(size_preset="normal"),
        MeshOptions(boundary_layer_target_surface_selectors=[{
            "kind":"nearest_surface_to_point", "point":[1e-6,0.,0.],
        }]),
        MeshOptions(boundary_layer_target_curve_selectors=[{
            "kind":"nearest_curve_to_point", "point":[1e-6,0.,0.],
        }]),
    ]
    for option in options:
        assert generators._stl_work_coordinate_scale(option) == 1.


def test_coordinate_conditioning_transforms_every_source_node_once():
    gmsh = Mock()
    generators._scale_stl_source_nodes(gmsh, 1e6)
    gmsh.model.mesh.affineTransform.assert_called_once_with(
        [1e6,0.,0.,0., 0.,1e6,0.,0., 0.,0.,1e6,0.])
    gmsh.reset_mock()
    generators._scale_stl_source_nodes(gmsh, 1.)
    gmsh.model.mesh.affineTransform.assert_not_called()


def test_work_mesh_returns_si_nodes_and_global_and_domain_volume_statistics():
    quality = MeshQualityReport(n_elements=2, sicn_min=1., sicn_max=1., sicn_mean=1.,
        sicn_p5=1., sicn_histogram=[], gamma_min=1., gamma_mean=1.,
        gamma_histogram=[], avg_quality=1., volume_min=1., volume_max=2., volume_mean=1.5,
        volume_std=.5, element_volume=[1.,2.])
    nodes = np.array([
        [0.,0.,0.], [1.,0.,0.], [0.,2.,0.], [0.,0.,3.],
        [3.,0.,0.], [5.,0.,0.], [3.,2.,0.], [3.,0.,3.],
    ])
    mesh = MeshData.from_legacy_tet4(
        nodes=nodes, elements=[[0,1,2,3],[4,5,6,7]], element_markers=[1,1],
        boundary_faces=[], boundary_markers=[], quality=quality,
        per_domain_quality={1:quality},
    )
    converted = generators._stl_mesh_in_si(mesh, 1e6)
    np.testing.assert_allclose(converted.nodes, nodes / 1e6, rtol=1e-14, atol=0.)
    vertices = converted.nodes[converted.cell_nodes.reshape(-1,4)]
    volumes = np.linalg.det(np.stack([
        vertices[:,1]-vertices[:,0], vertices[:,2]-vertices[:,0],
        vertices[:,3]-vertices[:,0],
    ], axis=1)) / 6
    for report in (converted.quality, converted.per_domain_quality[1]):
        assert np.isclose(report.volume_mean,1.5e-18,rtol=1e-14,atol=0.)
        np.testing.assert_allclose(report.element_volume,volumes,rtol=1e-14,atol=0.)
    np.testing.assert_array_equal(mesh.nodes,nodes)
    np.testing.assert_array_equal(converted.cell_nodes,mesh.cell_nodes)
    np.testing.assert_array_equal(converted.element_markers,mesh.element_markers)
