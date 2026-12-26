"""Geometry checks use Lagrange positions, independently of any field basis."""
import unittest
from itertools import combinations, product

import numpy as np

from fullmag.meshing._quadratic_geometry import tet10_quality


def reference():
    v = np.vstack((np.zeros(3), np.eye(3)))
    return np.vstack((v, [0.5 * (v[i] + v[j]) for i, j in combinations(range(4), 2)]))


class TestQuadraticGeometry(unittest.TestCase):
    def test_exact_affine_case_and_shifted_edge(self):
        flat = reference()
        shifted = reference()
        shifted[7, 0] += 0.2  # x -> x + 0.8xy, det = 1 + 0.8y
        data = np.stack((flat, shifted))
        q = tet10_quality(data)
        np.testing.assert_allclose(q.lower_bound, [1, 1], atol=1e-12, rtol=0)
        np.testing.assert_allclose(q.minimum_corner, [1, 1], atol=1e-12, rtol=0)
        np.testing.assert_allclose(q.volume_m3, [1/6, 1/5], atol=1e-14, rtol=0)
        self.assertTrue(q.positive.all())

    def test_fold_between_gauss_points(self):
        # x -> x + 4 delta x lambda_0. Positive net volume and 64 positive
        # quadrature samples can coexist with a reversed patch near vertex 1.
        data = reference()
        delta = 0.251
        data[4, 0] += delta
        points = 0.5 * (np.polynomial.legendre.leggauss(4)[0] + 1)
        for a, b, c in product(points, repeat=3):
            self.assertGreater(1 + 4 * delta * ((1-a)*(1-b)*(1-c)-a), 0)
        q = tet10_quality(data[None])
        self.assertAlmostEqual(q.volume_m3[0], 1/6, places=14)
        self.assertAlmostEqual(q.minimum_corner[0], -0.004, places=12)
        self.assertLessEqual(q.lower_bound[0], q.minimum_corner[0])
        self.assertFalse(q.positive[0])

    def test_inconclusive_bound_does_not_imply_a_fold(self):
        # det = (1-2x)^2 + (0.2x)^2 > 0. The coefficient of x in
        # the degree-elevated univariate Bernstein form is -1/3.
        x, y, z = reference().T
        nodes = np.column_stack((x, (1-2*x)*y + 0.2*x*z, (1-2*x)*z - 0.2*x*y))
        q = tet10_quality(nodes[None])
        self.assertAlmostEqual(q.lower_bound[0], -1/3, places=12)
        self.assertAlmostEqual(q.minimum_corner[0], 1, places=12)
        self.assertFalse(q.positive[0])

    def test_si_units_and_orientation_preserving_rigid_motion(self):
        nodes = reference()
        nodes[4, 0] += 0.2
        rotation = np.array([[0, -1, 0], [1, 0, 0], [0, 0, 1]])
        nanoscale = (nodes @ rotation + [200, 30, -50]) * 1e-9
        q = tet10_quality(np.stack((nodes, nanoscale)))
        np.testing.assert_allclose(q.lower_bound, [0.2, 0.2], atol=1e-12, rtol=0)
        np.testing.assert_allclose(q.volume_m3, [1/6, 1e-27/6], atol=0, rtol=1e-12)
        self.assertTrue(q.positive.all())

    def test_nearly_collapsed_corner_is_not_certified(self):
        data = reference()
        data[4, 0] = np.nextafter(0.75, 0.5)
        q = tet10_quality(data[None])
        self.assertLessEqual(q.lower_bound[0], q.roundoff_margin[0])
        self.assertFalse(q.positive[0])

    def test_invalid_inputs(self):
        data = reference()
        for bad in (data, data[None, :9], np.empty((0, 10, 3)),
                    np.full((1, 10, 3), np.nan), np.full((1, 10, 3), np.inf)):
            with self.assertRaises(ValueError):
                tet10_quality(bad)
        for bad in (data * [1, 0, 1], data * [-1, 1, 1]):
            with self.assertRaisesRegex(ValueError, "affine.*1"):
                tet10_quality(np.stack((data, bad)))

    def test_subnormal_reference_cannot_certify_zero_volume(self):
        with self.assertRaisesRegex(ValueError, "affine"):
            tet10_quality(reference()[None] * 2e-108)

    def test_complex_coordinates_are_not_silently_truncated(self):
        with self.assertRaisesRegex(ValueError, "real"):
            tet10_quality(reference()[None] + 1j)

    def test_last_chunk_keeps_original_index(self):
        data = np.repeat(reference()[None], 4101, axis=0)
        data[-1, 4, 0] += 0.3
        q = tet10_quality(data)
        np.testing.assert_array_equal(np.flatnonzero(~q.positive), [4100])
        self.assertAlmostEqual(q.lower_bound[-1], -0.2, places=12)
