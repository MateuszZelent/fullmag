"""Shared OCC geometry must survive Gmsh and MeshData reindexing."""

from __future__ import annotations

import importlib.util
import unittest
from dataclasses import replace
from itertools import combinations
from types import SimpleNamespace

import numpy as np

from fullmag.meshing._gmsh_extraction import _extract_mesh_data
from fullmag.meshing._gmsh_quadratic import curved_occ_entities, occ_quadratic_candidate
from fullmag.meshing._gmsh_types import MeshData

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
