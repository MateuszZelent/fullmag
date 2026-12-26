"""Validate repairs on an edge star with constrained and unconstrained faces."""
from __future__ import annotations

from itertools import combinations
import unittest

import numpy as np

from fullmag.meshing._gmsh_types import MeshData
from fullmag.meshing._quadratic_mesh import QuadraticGeometry
from fullmag.meshing._quadratic_projection import certify_quadratic_candidate


def edge_star(z=0.7, *, scale=1.0, markers=(3, 3, 3), tagged=False):
    nodes = np.array([[0, 0, -1], [0, 0, 1], [1, 0, 0],
                      [-0.5, 0.9, 0], [-0.5, -0.9, 0]]) * scale
    mesh = MeshData.from_legacy_tet4(
        nodes=nodes,
        elements=[[0, 1, 2, 3], [0, 1, 3, 4], [0, 1, 4, 2]],
        element_markers=markers, boundary_faces=[[0, 1, 2]] if tagged else [],
        boundary_markers=[7] if tagged else [],
    )
    edges = np.array(list(combinations(range(5), 2)))
    points = nodes[edges].mean(axis=1)
    points[0, 2] = z*scale
    return mesh, QuadraticGeometry(edges, points)


class TestProjection(unittest.TestCase):
    def test_valid_curved_geometry_keeps_every_bit(self):
        mesh, geo = edge_star(0.23)
        self.assertIs(certify_quadratic_candidate(mesh, geo), geo)

    def test_interior_edge_moves_once_for_all_neighbours_and_exterior_stays_fixed(self):
        for scale in (1., 1e-9, 1e3):
            mesh, geo = edge_star(scale=scale, markers=(0, 0, 0))
            before = geo.points_m.copy()
            repaired = certify_quadratic_candidate(mesh, geo)
            self.assertTrue(repaired.validate(mesh.nodes, mesh.elements,
                                              mesh.element_markers).positive.all())
            np.testing.assert_array_equal(repaired.points_m[1:], before[1:])
            np.testing.assert_array_equal(geo.points_m, before)
            self.assertLess(repaired.points_m[0, 2]/scale, 0.5)
            self.assertGreaterEqual(repaired.points_m[0, 2]/scale, 0.45-1e-14)
            self.assertIsNone(mesh.quadratic_geometry)

    def test_repair_includes_almost_folded_neighbours_before_certification(self):
        mesh, first = edge_star(.7)
        _, second = edge_star(.499999)
        shift = [3., 0., 0.]
        both = MeshData.from_legacy_tet4(
            nodes=np.vstack((mesh.nodes, mesh.nodes + shift)),
            elements=np.vstack((mesh.elements, mesh.elements + 5)),
            element_markers=[1]*6, boundary_faces=[], boundary_markers=[],
        )
        geo = QuadraticGeometry(
            np.vstack((first.edges, second.edges + 5)),
            np.vstack((first.points_m, second.points_m + shift)),
        )
        result = certify_quadratic_candidate(both, geo)
        ratios = result.quality(both.nodes, both.elements).lower_bound
        # The first edge hits the displacement cap. The disconnected star
        # can reach the target, even though its original orientation was positive.
        self.assertTrue(np.all(ratios[:3] > 0))
        self.assertGreaterEqual(ratios[3:].min(), 0.1-1e-12)

    def test_unmarked_interface_air_and_internal_cad_faces_stay_fixed(self):
        for markers, tagged, cad in (
            ((3, 3, 0), False, None),
            ((7, 9, 7), False, None),
            ((3, 3, 3), True, None),
            ((3, 3, 3), False, [[1, 4, 0]]),
        ):
            mesh, geo = edge_star(markers=markers, tagged=tagged)
            with self.assertRaisesRegex(ValueError, "cell .*marker .*refine"):
                certify_quadratic_candidate(mesh, geo, cad_faces=cad)

    def test_limit_is_total_distance_from_original_not_per_iteration(self):
        mesh, geo = edge_star(.505, scale=1e-9, markers=(0, 1, 1))
        with self.assertRaisesRegex(ValueError, "cell .*marker"):
            certify_quadratic_candidate(mesh, geo, interface_tolerance_m=4e-12)
        restored = certify_quadratic_candidate(mesh, geo, interface_tolerance_m=2e-11)
        delta = np.linalg.norm(restored.points_m - geo.points_m, axis=1)
        self.assertLessEqual(delta.max(), 2e-11)
        self.assertGreater(delta[0], 5e-12)
        np.testing.assert_array_equal(delta[1:], 0.)

    def test_unmarked_exterior_is_immutable_even_with_a_large_interface_limit(self):
        mesh, geo = edge_star(0.)
        points = geo.points_m.copy()
        points[1] = mesh.nodes[0]
        bad = QuadraticGeometry(geo.edges, points)
        with self.assertRaisesRegex(ValueError, "cell .*marker"):
            certify_quadratic_candidate(mesh, bad, interface_tolerance_m=10.)

    def test_rejects_bad_limits_before_any_change(self):
        mesh, geo = edge_star(.123)
        for limit in (True, -1, np.inf, np.nan, "0"):
            with self.assertRaisesRegex(ValueError, "interface_tolerance_m"):
                certify_quadratic_candidate(mesh, geo, interface_tolerance_m=limit)
