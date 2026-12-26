"""Shared OCC geometry must survive Gmsh and MeshData reindexing."""

from __future__ import annotations

import importlib.util
import unittest
from dataclasses import replace
from itertools import combinations, permutations
from types import SimpleNamespace
from unittest.mock import Mock, patch

import numpy as np

from fullmag.meshing import asset_pipeline as assets
from fullmag.meshing._gmsh_extraction import _extract_mesh_data
from fullmag.meshing._gmsh_generators import (
    generate_mesh, generate_mesh_from_file, generate_shared_domain_mesh_from_components,
)
from fullmag.meshing._gmsh_occ import generate_shared_domain_mesh_via_occ, is_occ_compatible
from fullmag.meshing._gmsh_quadratic import curved_occ_entities, occ_quadratic_candidate
from fullmag.meshing._gmsh_types import AirboxOptions, MeshData, MeshOptions
from fullmag.meshing.asset_pipeline import realize_fem_domain_mesh_asset_from_components_with_report
from fullmag.model.discretization import FEM
from fullmag.model.geometry import Box, Cylinder, ImportedGeometry, Translate

_XYZ = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [0, 0, -1]], dtype=float)
_TAGS = [29, 11, 40_000_000, 73, 2]
_FACES = [(0, 1, 2), (0, 2, 3), (0, 1, 3), (1, 2, 3),
          (0, 1, 4), (0, 2, 4), (1, 2, 4)]


def linear_mesh(scale=1e-6):
    return MeshData.from_legacy_tet4(
        nodes=_XYZ * scale,
        elements=[[0, 1, 2, 3], [0, 2, 1, 4]],
        element_markers=[50, 0],
        boundary_faces=[[2, 1, 0], [0, 2, 3]],
        boundary_markers=[10, 4],
        facet_roles=["material_interface", "exterior"],
        vertex_identity=dict(schema_version="mesh_vertex_identity.v1",
                             issuer="gmsh_node_tags.v1", vertex_ids=_TAGS),
    )


class FakeGmsh:
    """Two volumes. The curved interface disappears from a combined boundary."""

    def __init__(self):
        self.model = self
        self.mesh = self
        self.options = {"Mesh.SecondOrderLinear": 1., "Mesh.Renumber": 1.,
                        "Mesh.HighOrderOptimize": 2.}
        self.option = SimpleNamespace(getNumber=self.options.__getitem__,
                                      setNumber=self.options.__setitem__)
        self.kinds = {(2, 1): "BSpline surface"}
        self.order = 1
        self.edge_tags = {pair: 101 + i for i, pair in enumerate(combinations(range(5), 2))
                          if pair != (3, 4)}
        self.points = {tag: (_XYZ[a] + _XYZ[b]) / 2
                       for (a, b), tag in self.edge_tags.items()}
        self.points[self.edge_tags[0, 1]][1] -= 0.05
        self.points.update(zip(_TAGS, _XYZ.copy()))
        self.points[9] = np.full(3, 9.)  # Orphan point discarded by _extract_mesh_data.
        # Deliberately nonstandard edge orders reported by getElementProperties.
        self.local_edges = {11: [(0, 2), (1, 3), (2, 3), (0, 1), (0, 3), (1, 2)],
                            9: [(0, 2), (0, 1), (1, 2)]}
        self.tri3 = np.array(_TAGS)[list(_FACES)]
        self.tri6 = self._rows(9, _FACES[::-1])
        self.tet10 = self._rows(11, [(4, 1, 0, 2), (2, 3, 1, 0)])

    def _rows(self, kind, simplices):
        return np.array([
            [_TAGS[v] for v in row] +
            [self.edge_tags[tuple(sorted((row[i], row[j])))] for i, j in self.local_edges[kind]]
            for row in simplices
        ], dtype=np.uint64)

    def getEntities(self, dim):
        assert dim == 3
        return [(3, 50), (3, 71)]

    def getBoundary(self, entities, *, combined, oriented):
        assert not combined and not oriented
        if entities[0][0] == 3:
            return [(2, 1), (2, 2), (2, 1), (2, 3)]
        return [(1, tag + 10) for _, tag in entities]

    def getType(self, dim, tag):
        return self.kinds.get((dim, tag), "Line" if dim == 1 else "Plane")

    def getElements(self, dim):
        if self.order == 1:
            assert dim == 2
            kind, data = 2, self.tri3
        else:
            kind, data = (11, self.tet10) if dim == 3 else (9, self.tri6)
        return [kind], [np.arange(100, 100 + len(data))], [data.ravel()]

    def getElementProperties(self, kind):
        dim = 3 if kind == 11 else 2
        corners = _XYZ[:dim + 1, :dim]
        mids = [0.5 * (corners[a] + corners[b]) for a, b in self.local_edges[kind]]
        ref = np.vstack([corners, mids])
        return "simplex", dim, 2, len(ref), ref.ravel(), dim + 1

    def setOrder(self, order):
        assert order == 2 and not any(self.options.values())
        self.order = order

    def getNodes(self):
        tags = np.array(list(self.points)[::-1], dtype=np.uint64)
        return tags, np.array([self.points[t] for t in tags]).ravel(), []


class TestGmshQuadratic(unittest.TestCase):
    def test_internal_surface_and_air_curve_are_discovered_without_material_filters(self):
        gmsh = FakeGmsh()
        gmsh.kinds[1, 13] = "Circle"
        self.assertEqual(set(curved_occ_entities(gmsh)), {(2, 1), (1, 13)})
        gmsh.kinds.clear()
        self.assertIsNone(occ_quadratic_candidate(gmsh, linear_mesh(), scale_to_m=1e-6))
        self.assertEqual(gmsh.order, 1)

    def test_unknown_curve_requires_a_collapsed_occ_pole(self):
        gmsh = FakeGmsh()
        gmsh.kinds[1, 13] = "Unknown"
        gmsh.options["Geometry.Tolerance"] = 1e-8
        gmsh.model.occ = SimpleNamespace(getMass=Mock(return_value=4e-16))
        original = gmsh.getBoundary
        ends = [(0, 7), (0, 7)]
        gmsh.getBoundary = lambda e, **kw: ends if e[0][0] == 1 else original(e, **kw)
        gmsh.getElements = Mock(return_value=([], [], []))
        self.assertEqual(curved_occ_entities(gmsh), ((2, 1),))
        gmsh.model.occ.getMass.assert_called_once_with(1, 13)
        for length in (0.25, -1.0, np.inf, np.nan):
            gmsh.occ.getMass.return_value = length
            with self.subTest(length=length), self.assertRaisesRegex(ValueError, "CAD"):
                curved_occ_entities(gmsh)
        gmsh.occ.getMass.return_value = 0.0
        for points in ([], [(0, 7), (0, 8)]):
            ends[:] = points
            with self.subTest(points=points), self.assertRaisesRegex(ValueError, "CAD"):
                curved_occ_entities(gmsh)
        ends[:] = [(0, 7), (0, 7)]
        gmsh.getElements.return_value = ([1], [[1]], [[7, 7]])
        with self.assertRaisesRegex(ValueError, "CAD"):
            curved_occ_entities(gmsh)
        gmsh.getElements.return_value = ([], [], [])
        gmsh.kinds[1, 13] = "Discrete curve"
        with self.assertRaisesRegex(ValueError, "CAD"):
            curved_occ_entities(gmsh)
        gmsh.kinds[2, 1] = "Unknown"
        with self.assertRaisesRegex(ValueError, "CAD"):
            curved_occ_entities(gmsh)

    def test_sparse_tags_compaction_permutations_and_xyz_scale(self):
        gmsh = FakeGmsh()
        options = gmsh.options.copy()
        scale = np.array([1e-8, 2e-8, 3e-8])
        mesh = linear_mesh(scale)
        geometry = occ_quadratic_candidate(gmsh, mesh, scale_to_m=scale)
        self.assertEqual(gmsh.options, options)
        self.assertEqual(len(geometry.edges), 9)
        for edge, point in zip(geometry.edges, geometry.points_m):
            np.testing.assert_array_equal(point, gmsh.points[gmsh.edge_tags[tuple(edge)]] * scale)
        self.assertTrue(geometry.quality(mesh.nodes, mesh.elements).positive.all())
        np.testing.assert_array_equal(mesh.nodes, _XYZ * scale)
        np.testing.assert_array_equal(mesh.elements, linear_mesh().elements)

    def test_dense_tags_and_coincident_orphan_preserve_the_vertex_table(self):
        gmsh = FakeGmsh()
        gmsh.points[9] = _XYZ[0].copy()
        ids = {tag: i + 1 for i, tag in enumerate(gmsh.points)}
        remap = np.vectorize(ids.__getitem__, otypes=[np.uint64])
        gmsh.points = {ids[tag]: point for tag, point in gmsh.points.items()}
        gmsh.tri3, gmsh.tri6, gmsh.tet10 = map(remap, (gmsh.tri3, gmsh.tri6, gmsh.tet10))
        original = linear_mesh()
        mesh = replace(original, vertex_identity={
            **original.vertex_identity, "vertex_ids": remap(_TAGS).tolist()
        })
        result = occ_quadratic_candidate(gmsh, mesh, scale_to_m=1e-6)
        expected = occ_quadratic_candidate(FakeGmsh(), original, scale_to_m=1e-6)
        np.testing.assert_array_equal(result.edges, expected.edges)
        np.testing.assert_array_equal(result.points_m, expected.points_m)

    def test_repeated_unmarked_facet_before_and_after_elevation_is_rejected(self):
        gmsh = FakeGmsh()
        gmsh.tri3 = np.vstack((gmsh.tri3, gmsh.tri3[-1]))
        gmsh.tri6 = np.vstack((gmsh.tri6, gmsh.tri6[0]))
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            occ_quadratic_candidate(gmsh, linear_mesh(), scale_to_m=1e-6)

    def test_three_existing_edges_do_not_guarantee_a_tetrahedron_face(self):
        # Three tetrahedra around edge 01. Triangle 234 cuts across all three.
        gmsh = FakeGmsh()
        xyz = _XYZ.copy()
        xyz[4] = [0, -1, -1]
        gmsh.points[_TAGS[4]] = xyz[4]
        gmsh.edge_tags[3, 4] = 999
        for (i, j), tag in gmsh.edge_tags.items():
            gmsh.points[tag] = (xyz[i] + xyz[j]) / 2
        cells = [(0, 1, 2, 3), (0, 1, 3, 4), (0, 1, 4, 2)]
        gmsh.tet10 = gmsh._rows(11, cells)
        gmsh.tri3 = np.array(_TAGS)[[2, 3, 4]].reshape(1, 3)
        gmsh.tri6 = gmsh._rows(9, [(2, 3, 4)])
        mesh = MeshData.from_legacy_tet4(
            nodes=xyz * 1e-6, elements=cells, element_markers=[50, 0, 0],
            boundary_faces=[], boundary_markers=[], vertex_identity=linear_mesh().vertex_identity,
        )
        with self.assertRaisesRegex(ValueError, "tetrahedron face"):
            occ_quadratic_candidate(gmsh, mesh, scale_to_m=1e-6)

    def test_missing_identity_invalid_scale_and_non_cad_are_rejected(self):
        for mesh, scale in [(replace(linear_mesh(), vertex_identity=None), 1e-6),
                            (linear_mesh(), 0.), (linear_mesh(), np.nan)]:
            gmsh = FakeGmsh()
            with self.assertRaises(ValueError):
                occ_quadratic_candidate(gmsh, mesh, scale_to_m=scale)
            self.assertEqual(gmsh.order, 1)
        gmsh.kinds[2, 1] = "Discrete surface"
        with self.assertRaisesRegex(ValueError, "CAD"):
            curved_occ_entities(gmsh)

    def test_wrong_units_renumbered_vertices_or_connectivity_are_rejected(self):
        for case in ("scale", "renumber", "connectivity", "edge_is_vertex"):
            with self.subTest(case=case):
                gmsh = FakeGmsh()
                if case == "renumber":
                    gmsh.points[83] = gmsh.points.pop(73)
                    gmsh.tet10[gmsh.tet10 == 73] = 83
                    gmsh.tri6[gmsh.tri6 == 73] = 83
                elif case == "connectivity":
                    gmsh.tet10[1, 1] = _TAGS[4]
                elif case == "edge_is_vertex":
                    tag = gmsh.edge_tags[0, 1]
                    gmsh.tri6[gmsh.tri6 == tag] = _TAGS[2]
                    gmsh.tet10[gmsh.tet10 == tag] = _TAGS[2]
                with self.assertRaises(ValueError):
                    occ_quadratic_candidate(
                        gmsh, linear_mesh(), scale_to_m=1. if case == "scale" else 1e-6
                    )

    def test_invalid_reference_order_and_unmarked_or_missing_interface_are_rejected(self):
        for case in ("ambiguous", "unmarked", "missing", "unknown_node"):
            with self.subTest(case=case):
                gmsh = FakeGmsh()
                if case == "ambiguous":
                    gmsh.local_edges[11][-1] = (0, 1)
                elif case == "unmarked":
                    gmsh.tri6[0, 3:5] = gmsh.tri6[0, 4:2:-1]
                elif case == "missing":
                    gmsh.tri6 = gmsh.tri6[:-1]
                else:
                    gmsh.tet10[0, 9] = 9999
                with self.assertRaises(ValueError):
                    occ_quadratic_candidate(gmsh, linear_mesh(), scale_to_m=1e-6)

    def test_options_restored_even_on_failed_projection(self):
        gmsh = FakeGmsh()
        original = gmsh.options.copy()

        def fail(_order):
            raise RuntimeError("projection failed")

        gmsh.setOrder = fail
        with self.assertRaisesRegex(RuntimeError, "projection failed"):
            occ_quadratic_candidate(gmsh, linear_mesh(), scale_to_m=1e-6)
        self.assertEqual(gmsh.options, original)

    def test_auto_and_explicit_orders_apply_to_geometry_only(self):
        from fullmag.meshing._gmsh_quadratic import apply_occ_geometry

        mesh = linear_mesh()
        gmsh = FakeGmsh()
        certify = Mock(side_effect=lambda mesh, geometry, **kwargs: geometry)
        with patch.dict("sys.modules", {
            "fullmag.meshing._quadratic_projection":
                SimpleNamespace(certify_quadratic_candidate=certify),
        }):
            flat = apply_occ_geometry(gmsh, mesh, geometry_order="linear", scale_to_m=1e-6)
            self.assertIs(flat, mesh)
            gmsh.kinds.clear()
            auto = apply_occ_geometry(gmsh, mesh, geometry_order="auto", scale_to_m=1e-6)
            self.assertIs(auto, mesh)
            self.assertEqual(gmsh.order, 1)
            certify.assert_not_called()
            for order, model in (("quadratic", gmsh), ("auto", FakeGmsh())):
                result = apply_occ_geometry(model, mesh, geometry_order=order, scale_to_m=1e-6)
                self.assertEqual(model.order, 2)
                self.assertEqual(len(result.quadratic_geometry.edges), 9)
                self.assertIs(certify.call_args.args[1], result.quadratic_geometry)
                self.assertEqual(set(map(tuple, certify.call_args.kwargs["cad_faces"])), set(_FACES))
                np.testing.assert_array_equal(result.element_markers, [50, 0])
                self.assertIsNone(mesh.quadratic_geometry)
            certify.side_effect = ValueError("uncertified air cell")
            with self.assertRaisesRegex(ValueError, "uncertified air cell"):
                apply_occ_geometry(FakeGmsh(), mesh, geometry_order="auto", scale_to_m=1e-6)

    def test_imported_cad_preserves_scale_and_translation_before_finalize(self):
        import contextlib
        from fullmag.meshing import _gmsh_generators as generators

        scale = (1e-8, 2e-8, 3e-8)
        offset = (3e-8, -4e-8, 5e-8)
        source = ImportedGeometry("rod.step", scale=scale)
        geometry = Translate(geometry=source, offset=offset)
        gmsh = FakeGmsh()
        from fullmag.meshing._gmsh_cad_distance import CadDeviation
        gmsh.add = gmsh.initialize = gmsh.generate = Mock()
        gmsh.finalize = Mock()
        gmsh.occ = SimpleNamespace(importShapes=Mock(return_value=[(3, 50)]), synchronize=Mock())

        def certify(mesh, candidate, *, cad_faces):
            self.assertEqual(len(cad_faces), len(_FACES))
            self.assertFalse(gmsh.finalize.called)
            gmsh.options["Geometry.Tolerance"] = 1e-8
            np.testing.assert_array_equal(mesh.nodes, _XYZ * scale)
            return candidate

        with patch.dict("sys.modules", {
            "fullmag.meshing._quadratic_projection":
                SimpleNamespace(certify_quadratic_candidate=certify),
        }), patch(
            "fullmag.meshing._gmsh_adaptive.measure_cad_deviation",
            return_value=(CadDeviation(2, 35, 101, 2e-10, 12),),
        ) as measure, patch.multiple(
            generators,
            _import_gmsh=Mock(return_value=gmsh),
            _configure_gmsh_threads=Mock(),
            _apply_mesh_options=Mock(),
            _apply_post_mesh_options=Mock(),
            _GmshProgressLogger=Mock(return_value=contextlib.nullcontext()),
            _extract_mesh_data=Mock(return_value=linear_mesh(scale=1.0)),
        ):
            mesh = generate_mesh(geometry, hmax=1e-9, order=1, geometry_order="auto",
                                 options=MeshOptions(compute_quality=False))
        gmsh.finalize.assert_called_once()
        self.assertEqual(measure.call_count, 1)
        np.testing.assert_array_equal(measure.call_args.kwargs["scale_to_m"], scale)
        np.testing.assert_array_equal(mesh.nodes, _XYZ * scale + offset)
        report = mesh.statistics_ir("imported")["geometry_diagnostics"]
        self.assertEqual(report["surface"]["samples"], 12)
        self.assertAlmostEqual(report["resolution_m"], 3e-16, delta=1e-26)
        for edge, point in zip(mesh.quadratic_geometry.edges, mesh.quadratic_geometry.points_m):
            expected = gmsh.points[gmsh.edge_tags[tuple(edge)]] * scale + offset
            np.testing.assert_array_equal(point, expected)

    def test_asset_hints_reach_every_shared_occ_entry_point(self):
        for build in (
            assets.realize_fem_domain_mesh_asset,
            assets.realize_fem_domain_mesh_asset_from_components,
            realize_fem_domain_mesh_asset_from_components_with_report,
        ):
            for order in ("auto", "quadratic"):
                with self.subTest(build=build.__name__, order=order), patch(
                    "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
                    side_effect=ValueError("rejected Tet10"),
                ) as occ, patch.object(assets, "_import_trimesh") as stl:
                    with self.assertRaisesRegex(ValueError, "rejected Tet10"):
                        build(
                            [Cylinder(2e-7, 5e-7, name="body")],
                            FEM(order=1, hmax=1e-7, geometry_order=order),
                            study_universe=dict(mode="manual", size=[3e-6] * 3, airbox_hmax=4e-7),
                        )
                    self.assertEqual(occ.call_args.kwargs["geometry_order"], order)
                    stl.assert_not_called()

    def test_asset_preview_resolves_geometry_without_changing_legacy_calls(self):
        body = Box((1e-6,) * 3, name="body")
        flat = linear_mesh()
        mapped = replace(
            flat, quadratic_geometry=occ_quadratic_candidate(FakeGmsh(), flat, scale_to_m=1e-6),
        )
        for hint, kwargs, expected in (
            (None, {}, None),
            ("linear", {}, None),
            (None, {"geometry_order": "linear"}, None),
            ("auto", {}, "auto"),
            ("quadratic", {}, "quadratic"),
            ("auto", {"geometry_order": "auto"}, "auto"),
            (None, {"geometry_order": "quadratic"}, "quadratic"),
        ):
            with self.subTest(hint=hint, kwargs=kwargs), patch.object(
                assets, "generate_mesh", return_value=mapped if expected else flat,
            ) as generate, patch.object(assets, "build_surface_preview_payload", return_value=None):
                hints = FEM(order=1, hmax=1e-7, geometry_order=hint)
                assets.realize_fem_mesh_asset(body, hints, **kwargs)
                if expected is None:
                    self.assertNotIn("geometry_order", generate.call_args.kwargs)
                else:
                    self.assertEqual(generate.call_args.kwargs["geometry_order"], expected)

    def test_asset_geometry_conflicts_fail_before_generation(self):
        body = Box((1e-6,) * 3)
        for hint, order in permutations(("linear", "auto", "quadratic"), 2):
            hints = FEM(order=1, hmax=1e-7, geometry_order=hint)
            with self.subTest(hint=hint, order=order), patch.object(assets, "generate_mesh") as generate:
                with self.assertRaisesRegex(ValueError, "conflicts with FEM.geometry_order"):
                    assets.realize_fem_mesh_asset(body, hints, geometry_order=order)
                with self.assertRaisesRegex(ValueError, "conflicts with FEM.geometry_order"):
                    assets.realize_fem_domain_mesh_asset([body], hints, geometry_order=order)
                generate.assert_not_called()
        for order in ("", None, "P2"):
            with self.subTest(order=order), self.assertRaisesRegex(ValueError, "geometry_order"):
                assets.realize_fem_mesh_asset(body, FEM(order=1, hmax=1e-7), geometry_order=order)

    def test_asset_saved_map_distinguishes_unset_from_explicit_linear(self):
        mesh = linear_mesh()
        curved = replace(
            mesh, quadratic_geometry=occ_quadratic_candidate(FakeGmsh(), mesh, scale_to_m=1e-6),
        )
        body = Box((1e-6,) * 3)
        legacy = FEM(order=1, hmax=1e-7, mesh="saved.npz")
        linear = replace(legacy, geometry_order="linear")
        with patch.object(MeshData, "load", return_value=curved), patch.object(
            assets, "build_surface_preview_payload", return_value=None,
        ):
            self.assertIsNotNone(assets.realize_fem_mesh_asset(body, legacy).quadratic_geometry)
            for hints, kwargs in ((linear, {}), (legacy, {"geometry_order": "linear"})):
                with self.assertRaisesRegex(ValueError, "conflicts with fem_geometry_order"):
                    assets.realize_fem_mesh_asset(body, hints, **kwargs)
        workflow = {"frozen_magnetic_submesh_source": {"air_mesh_source": "air.npz"}}
        for magnet, air in ((mesh, curved), (curved, mesh)):
            with self.subTest(curved_air=air is curved), patch.object(
                assets, "_validate_domain_mesh_workflow", return_value=SimpleNamespace(mesh=magnet),
            ), patch.object(MeshData, "load", return_value=air):
                with self.assertRaisesRegex(ValueError, "conflicts with fem_geometry_order"):
                    assets.realize_fem_domain_mesh_asset(
                        [body], FEM(order=1, hmax=1e-7, geometry_order="linear"),
                        study_universe=dict(mode="manual", size=[3e-6] * 3, airbox_hmax=4e-7),
                        mesh_workflow=workflow,
                    )

    def test_curved_occ_failure_cannot_retry_with_stl(self):
        for order, field_order in (("auto", 1), ("quadratic", 2)):
            with self.subTest(order=order), patch(
                "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
                side_effect=ValueError("rejected Tet10"),
            ) as occ, patch("fullmag.meshing.asset_pipeline._import_trimesh") as stl:
                with self.assertRaisesRegex(ValueError, "rejected Tet10"):
                    realize_fem_domain_mesh_asset_from_components_with_report(
                        [Box((1e-6, 1e-6, 1e-6), name="body")],
                        FEM(order=field_order, maximum_element_size=2e-7),
                        study_universe=dict(mode="manual", size=[3e-6] * 3, airbox_hmax=4e-7),
                        geometry_order=order,
                    )
                self.assertEqual(occ.call_args.kwargs["geometry_order"], order)
                self.assertEqual(occ.call_args.kwargs["order"], field_order)
                stl.assert_not_called()

    def test_mixed_stl_and_cad_cannot_erase_the_curved_body(self):
        for order in ("auto", "quadratic"):
            with self.subTest(order=order), patch(
                "fullmag.meshing.asset_pipeline._import_trimesh"
            ) as stl:
                with self.assertRaisesRegex(ValueError, "OCC-compatible CAD"):
                    realize_fem_domain_mesh_asset_from_components_with_report(
                        [Cylinder(2e-7, 5e-7), ImportedGeometry("surface.stl", name="facets")],
                        FEM(order=1, maximum_element_size=2e-7),
                        study_universe=dict(mode="manual", size=[3e-6] * 3, airbox_hmax=4e-7),
                        geometry_order=order,
                    )
                stl.assert_not_called()

    def test_embedded_geometry_and_explicit_non_cad_inputs(self):
        mesh = linear_mesh()
        candidate = occ_quadratic_candidate(FakeGmsh(), mesh, scale_to_m=1e-6)
        curved = replace(mesh, quadratic_geometry=candidate)
        with patch.object(MeshData, "load", return_value=curved):
            self.assertIs(generate_mesh_from_file(
                "saved.npz", 1e-7, geometry_order="quadratic"
            ).quadratic_geometry, candidate)
        with patch.object(MeshData, "load", return_value=mesh):
            self.assertIs(generate_mesh_from_file("saved.json", 1e-7, geometry_order="auto"), mesh)
            for source in ("saved.json", "facets.stl", "volume.vtk"):
                with self.assertRaisesRegex(ValueError, "quadratic"):
                    generate_mesh_from_file(source, 1e-7, geometry_order="quadratic")
        with self.assertRaisesRegex(ValueError, "quadratic"):
            generate_shared_domain_mesh_from_components([], hmax=1e-7, geometry_order="quadratic")
        with self.assertRaisesRegex(ValueError, "geometry_order"):
            generate_mesh_from_file("body.step", 1e-7, geometry_order="P2")
        with self.assertRaisesRegex(ValueError, "quadratic"):
            generate_mesh(Box((1., 1., 1.)), 0.1, geometry_order="quadratic",
                          options=MeshOptions(mesh_strategy="swept_prism"))
        for suffix in ("STEP", "stp", "igs", "iges", "brep", "stl", "npz"):
            model = Translate(geometry=ImportedGeometry("solid." + suffix), offset=(0., 0., 1.))
            self.assertFalse(is_occ_compatible([model]))
            self.assertEqual(is_occ_compatible([model], allow_cad_imports=True),
                             suffix not in {"stl", "npz"})

    @unittest.skipUnless(importlib.util.find_spec("gmsh"), "Gmsh is optional")
    def test_real_generators_dispatch_by_cad_independently_of_field_order(self):
        box = Box((40e-9, 40e-9, 40e-9), name="box")
        self.assertIsNone(generate_mesh(box, 12e-9, order=2, geometry_order="auto").quadratic_geometry)
        cylinder = Cylinder(radius=20e-9, height=40e-9, name="magnet")
        self.assertIsNone(generate_mesh(cylinder, 8e-9, order=2).quadratic_geometry)
        mesh = generate_shared_domain_mesh_via_occ(
            [cylinder], hmax=6e-9, order=1, geometry_order="auto",
            airbox=AirboxOptions(size=(120e-9, 120e-9, 120e-9), center=(0., 0., 0.),
                                 maximum_element_size=15e-9),
        ).mesh
        self.assertGreaterEqual(len(np.unique(mesh.element_markers)), 2)
        q = mesh.quadratic_geometry.validate(mesh.nodes, mesh.elements, mesh.element_markers)
        self.assertTrue(q.positive.all())
        edges = mesh.quadratic_geometry.edges
        self.assertGreater(np.linalg.norm(
            mesh.quadratic_geometry.points_m - mesh.nodes[edges].mean(axis=1), axis=1
        ).max(), 1e-12)

    @unittest.skipUnless(importlib.util.find_spec("gmsh"), "Gmsh is optional")
    def test_real_occ_sphere_and_surrounding_air_share_curved_interface(self):
        import gmsh

        gmsh.initialize()
        try:
            gmsh.option.setNumber("General.Terminal", 0)
            model = gmsh.model
            model.add("ball_in_air")
            box = model.occ.addBox(-2, -2, -2, 4, 4, 4)
            ball = model.occ.addSphere(0, 0, 0, 1)
            _, groups = model.occ.fragment([(3, box)], [(3, ball)])
            model.occ.synchronize()
            magnet = groups[1]
            air = sorted(set(groups[0]) - set(magnet))
            model.addPhysicalGroup(3, [tag for _, tag in magnet], 1)
            model.addPhysicalGroup(3, [tag for _, tag in air], 2)
            model.setPhysicalName(3, 2, "air")
            interface = model.getBoundary(magnet, oriented=False)
            model.addPhysicalGroup(2, [tag for _, tag in interface], 10)
            gmsh.option.setNumber("Mesh.MeshSizeMax", 0.35)
            model.mesh.generate(3)
            raw = _extract_mesh_data(gmsh, has_physical_groups=True).oriented_copy()
            mesh = replace(raw, nodes=raw.nodes * 1e-6)
            geometry = occ_quadratic_candidate(gmsh, mesh, scale_to_m=1e-6)
            quality = geometry.quality(mesh.nodes, mesh.elements)
            volume = quality.volume_m3[mesh.element_markers == 1].sum()
            self.assertAlmostEqual(volume / 1e-18, 4 * np.pi / 3, delta=0.01)
            self.assertAlmostEqual(quality.volume_m3.sum() / 1e-18, 64., places=10)
        finally:
            gmsh.finalize()
