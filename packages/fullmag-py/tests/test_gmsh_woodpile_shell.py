"""Curved shell from authored layers, including air in the closed cavity."""
from __future__ import annotations

import importlib.util
import math
import unittest

import numpy as np

from fullmag.meshing._shell_topology import ShellGeometry, shell_facets
from fullmag.model.geometry import Box, Difference, Woodpile


def _stack(coating_nm, *, separation_nm=350., count=1):
    r = 125. + coating_nm
    layer = Woodpile(
        layers=1, rods_per_layer=count, radius=r * 1e-9, half_height=(350. + coating_nm) * 1e-9,
        length=(1600. + 2. * r) * 1e-9, pitch=1000. * 1e-9,
    )
    z = separation_nm / 2 * 1e-9
    first = layer.transform(
        translation=(0., 0., -z), rotation_quat=(0., 0., math.sqrt(.5), math.sqrt(.5)),
    )
    return first.union(layer.translate((0., 0., z)))


def _build(shape, **overrides):
    from fullmag.meshing._gmsh_woodpile_shell import generate_woodpile_shell

    options = dict(
        universe_size=(5e-6, 5e-6, 5e-6), universe_center=(0., 0., 0.),
        air_hmax=1e-6, growth_rate=1.95, hmax=115e-9, hmin=20e-9,
        params=dict(
            cap_start=720e-9, cap_maximum_element_size=85e-9, transition_distance=150e-9,
            grading_half_size=(955e-9, 955e-9, 555e-9), interface_tolerance=10e-9,
        ),
    )
    options.update(overrides)
    return generate_woodpile_shell(shape, **options)


class TestFacets(unittest.TestCase):
    def test_orders_facets_by_global_key_and_orients_interface_out_of_material(self):
        for offset in (0, 1 << 22):
            elements = offset + np.array([[0, 2, 1, 4], [0, 1, 2, 3]])
            interface, exterior = shell_facets(elements, np.array([0, 1]))
            np.testing.assert_array_equal(interface - offset, [[0, 2, 1]])
            np.testing.assert_array_equal(
                np.sort(exterior, axis=1) - offset,
                [[0, 1, 3], [0, 1, 4], [0, 2, 3], [0, 2, 4], [1, 2, 3], [1, 2, 4]],
            )
            with self.assertRaisesRegex(ValueError, "exterior"):
                shell_facets(elements, np.array([0, 1]), require_closed_shell=True)

    def test_air_components_must_have_disjoint_fem_nodes(self):
        from itertools import permutations, product

        cells, markers, owners = [], [], []
        for ijk in product(range(5), repeat=3):
            material = all(1 <= i < 4 for i in ijk) and ijk != (2, 2, 2)
            for axes in permutations(range(3)):
                steps = np.eye(3, dtype=int)[list(axes)]
                vertices = ijk + np.vstack((np.zeros(3, int), steps.cumsum(axis=0)))
                if np.linalg.det(steps) < 0:
                    vertices[[1, 2]] = vertices[[2, 1]]
                cells.append(np.ravel_multi_index(vertices.T, (6, 6, 6)))
                markers.append(int(material))
                owners.append(ijk)
        shell_facets(cells, markers, require_closed_shell=True)
        for corner in [(1, 1, 2), (1, 1, 1)]:
            pinched = [0 if cell == corner else mat for cell, mat in zip(owners, markers)]
            with self.subTest(corner=corner), self.assertRaisesRegex(ValueError, "air.*node"):
                shell_facets(cells, pinched, require_closed_shell=True)

    def test_nonmanifold_and_inconsistently_oriented_faces_are_rejected(self):
        cells = np.array([[0, 1, 2, 3], [0, 1, 2, 4], [0, 2, 1, 5]])
        with self.assertRaisesRegex(ValueError, "nonmanifold"):
            shell_facets(cells, np.array([0, 1, 0]))
        with self.assertRaisesRegex(ValueError, "orientation"):
            shell_facets(cells[:2], np.array([0, 1]))


class TestGeometry(unittest.TestCase):
    def test_rotation_and_spacing_come_from_both_authored_layers(self):
        from fullmag.meshing._gmsh_woodpile_shell import _stack_rods

        for spacing in (350., 333.):
            spec, rods = _stack_rods(_stack(30., separation_nm=spacing, count=2))
            self.assertEqual(spec.radius, 155. * 1e-9)
            self.assertEqual([r.axis for r in rods], ["y", "y", "x", "x"])
            z = spacing * .5
            np.testing.assert_array_equal(
                [r.center_nm for r in rods],
                [[-500., 0., -z], [500., 0., -z], [0., -500., z], [0., 500., z]],
            )

    def test_rejects_another_csg_instead_of_substituting_a_known_stack(self):
        with self.assertRaisesRegex(ValueError, "Difference"):
            _build(Box(size=(1e-6, 1e-6, 1e-6)))
        with self.assertRaisesRegex(ValueError, "aligned"):
            _build(Difference(_stack(30.), _stack(0., separation_nm=340.)))
        with self.assertRaisesRegex(ValueError, "scale"):
            _build(Difference(_stack(30.).transform(scale=(1., 1., 2.)), _stack(0.)))

    def test_rejects_box_clipping_and_inconsistent_size_limits_before_gmsh(self):
        shell = Difference(_stack(30.), _stack(0.))
        with self.assertRaisesRegex(ValueError, "universe"):
            _build(shell, universe_size=(1e-6, 2e-6, 5e-6))
        with self.assertRaisesRegex(ValueError, "minimum"):
            _build(shell, hmin=90e-9)
        with self.assertRaisesRegex(ValueError, "growth"):
            _build(shell, growth_rate=float("nan"))


@unittest.skipUnless(importlib.util.find_spec("gmsh"), "Gmsh Python SDK is required")
class TestGmshShell(unittest.TestCase):
    def test_two_rods_build_one_conforming_curved_shell_in_air(self):
        work = ShellGeometry()
        mesh, report = _build(Difference(_stack(30.), _stack(0.)), work_geometry=work)
        np.testing.assert_array_equal(
            work.positions_nm * 1e-9, np.vstack((mesh.nodes, mesh.quadratic_geometry.points_m)),
        )
        self.assertEqual(set(mesh.element_markers), {0, 1})
        self.assertEqual(set(mesh.boundary_markers), {100, 200})
        self.assertTrue(np.all(mesh.facet_roles[mesh.boundary_markers == 100] == "exterior"))
        self.assertTrue(np.all(mesh.facet_roles[mesh.boundary_markers == 200] == "material_interface"))
        shell_facets(mesh.elements, mesh.element_markers, require_closed_shell=True)
        quality = mesh.quadratic_geometry.validate(mesh.nodes, mesh.elements, mesh.element_markers)
        self.assertGreater(float(quality.lower_bound.min()), 0.1)
        self.assertLessEqual(report["correction_max_m"], 10e-9)
        self.assertEqual(report["rod_count"], 2)
        self.assertAlmostEqual(quality.volume_m3.sum() / (5e-6)**3, 1., places=10)
        self.assertAlmostEqual(
            quality.volume_m3[mesh.element_markers == 1].sum() / report["cad_volume_m3"],
            1., delta=0.02,
        )


class TestCorrection(unittest.TestCase):
    def setUp(self):
        self.vertices = np.vstack((np.zeros((1, 3)), np.eye(3) * 100.))
        self.edges = np.array(np.triu_indices(4, 1)).T
        self.straight = self.vertices[self.edges].mean(axis=1)
        self.cells = np.arange(4).reshape(1, 4)

    def correct(self, candidate, tolerance_nm, *, fixed=()):
        from fullmag.meshing._shell_correction import correct_edges_nm

        fixed_mask = np.isin(np.arange(6), fixed)
        return correct_edges_nm(
            self.vertices, self.cells, np.arange(6).reshape(1, 6), self.straight,
            candidate, ~fixed_mask, fixed_mask, tolerance_nm=tolerance_nm,
        )

    def test_zero_displacement_budget_preserves_exact_input_points(self):
        self.vertices[:, 0] -= 49.
        self.straight = self.vertices[self.edges].mean(axis=1)
        candidate = self.straight.copy()
        candidate[0, 0] = 0.1
        points, report = self.correct(candidate, 0., fixed=range(1, 6))
        self.assertEqual(report["correction_max_m"], 0.)
        np.testing.assert_array_equal(points, candidate)

    def test_zero_budget_permits_repair_using_interior_nodes_only(self):
        from fullmag.meshing._shell_correction import correct_edges_nm

        candidate = self.straight.copy()
        candidate[0] = [50., 0., 24.]
        skin = np.array([True, True, False, True, False, False])
        points, report = correct_edges_nm(
            self.vertices, self.cells, np.arange(6).reshape(1, 6), self.straight,
            candidate, skin, np.zeros(6, bool), tolerance_nm=0.,
        )
        self.assertLess(report["raw_min_relative_det_j"], 0.1)
        self.assertEqual(report["correction_max_m"], 0.)
        np.testing.assert_array_equal(points[skin], candidate[skin])

    def test_correction_scopes_blas_threads_for_numpy_and_scipy_even_on_error(self):
        from unittest.mock import patch
        import scipy.optimize
        from threadpoolctl import threadpool_info, threadpool_limits
        from fullmag.meshing import _shell_correction as correction

        def blas_threads():
            return {lib["filepath"]: lib["num_threads"] for lib in threadpool_info()
                    if lib["user_api"] == "blas"}

        candidate = self.straight.copy()
        candidate[0, 0] = 80.
        corner = correction._corner_step
        observations = []

        def observe(*args):
            observations.append(blas_threads())
            return corner(*args)

        with threadpool_limits(limits=2, user_api="blas"):
            outer = blas_threads()
            with patch.object(correction, "_corner_step", side_effect=observe):
                _, report = self.correct(candidate, 5., fixed=range(1, 6))
                self.assertEqual(blas_threads(), outer)
                with self.assertRaisesRegex(ValueError, "interface_tolerance"):
                    self.correct(candidate, 4., fixed=range(1, 6))
                self.assertEqual(blas_threads(), outer)
        self.assertTrue(observations)
        self.assertTrue(all(n == 1 for libs in observations for n in libs.values()))
        self.assertEqual(report["correction_blas_threads"], 1)
        self.assertEqual(report["numpy_version"], np.__version__)
        self.assertEqual(report["scipy_version"], scipy.__version__)

    def test_inverted_corner_is_repaired_within_budget_or_rejected(self):
        candidate = self.straight.copy()
        candidate[0, 0] = 80.
        fixed = range(1, 6)
        points, report = self.correct(candidate, 5., fixed=fixed)
        # The constraint normal at this vertex is parallel to (1, 1, 1).
        self.assertAlmostEqual(np.linalg.norm(points[0] - candidate[0]), 8.5 / math.sqrt(3), places=2)
        np.testing.assert_array_equal(points[1:], candidate[1:])
        self.assertEqual(report["raw_below_limit_cells"], 1)
        self.assertGreater(report["correction_max_m"], 4.e-9)
        self.assertLessEqual(report["correction_max_m"], 5.e-9)
        with self.assertRaisesRegex(ValueError, "interface_tolerance"):
            self.correct(candidate, 4., fixed=fixed)
        self.assertEqual(candidate[0, 0], 80.)

    def test_mixed_bernstein_coefficient_can_fail_even_when_all_corners_pass(self):
        from fullmag.meshing._quadratic_geometry import tet10_quality

        candidate = np.array([
            [34., -16., -2.], [16., 35., -2.], [8., -12., 59.],
            [42., 62., 3.], [52., -13., 49.], [14., 31., 60.],
        ])

        def quality(points):
            return tet10_quality(np.vstack((self.vertices, points))[None] * 1e-9)

        self.assertGreater(quality(candidate).minimum_corner[0], .2)
        self.assertLess(quality(candidate).lower_bound[0], .01)
        corrected, report = self.correct(candidate, 4.)
        self.assertGreater(quality(corrected).lower_bound[0], .1)
        self.assertGreater(report["bernstein_passes"], 0)
        repeated, _ = self.correct(candidate, 4.)
        np.testing.assert_array_equal(corrected, repeated)

    def test_unchanged_valid_candidate_and_no_silent_reorientation(self):
        candidate = self.straight.copy()
        candidate[0] += [1., 2., 3.]
        corrected, report = self.correct(candidate, 0.)
        np.testing.assert_array_equal(corrected, candidate)
        self.assertEqual(report["correction_max_m"], 0.)
        self.cells[0, :2] = [1, 0]
        with self.assertRaisesRegex(ValueError, "orientation"):
            self.correct(candidate, 10.)
