"""Regression checks for the masked FDM Gamma reference calculation."""
import unittest

import numpy as np

from solve_gamma import GammaOperator, MU0, periodic_tensor, solve_modes, spectrum_line
from verify_fdm_multilayer_independent_oracle import cubature_cell_pair_tensor

GAMMA = 2.211e5


def fixture(mask, direction, bias):
    m0 = np.zeros((*mask.shape, 3))
    m0[mask] = direction
    return GammaOperator(m0, mask, (5e-9,)*3, bias, 8e5, 13e-12, (2, 2))


class GammaChecks(unittest.TestCase):
    def test_display_line_is_centered_and_has_requested_width(self):
        centers = np.array([4e9, 5e9, 5.02e9, 7e9])
        grid, curve = spectrum_line(centers, [0, 0.6, 0, 0], width_hz=40e6)
        self.assertTrue(np.all(np.diff(grid) > 0))
        self.assertLessEqual(len(grid), 4000)
        self.assertEqual(grid[curve.argmax()], centers[1])
        self.assertAlmostEqual(max(curve), 0.6)
        self.assertAlmostEqual(curve[grid == centers[2]].item(), 0.3)
        with self.assertRaises(ValueError):
            spectrum_line(centers[::-1], np.ones(4))
        with self.assertRaises(ValueError):
            spectrum_line(centers, np.ones(4), width_hz=0)

    def test_uniform_kittel(self):
        op = fixture(np.ones((1, 6, 8), bool), (1, 0, 0), (0.05, 0, 0))
        f, modes, residuals, _ = solve_modes(op, GAMMA, 3)
        diagonal = op.symbol[:3, 0, 0, 0]
        restoring = 0.05 + diagonal[0] - diagonal[1:]
        kittel = GAMMA * np.sqrt(np.prod(restoring)) / (2 * np.pi * MU0)
        np.testing.assert_allclose(f[0], kittel, rtol=1e-8)
        self.assertLess(float(np.max(residuals)), 1e-7)
        self.assertLess(np.std(modes[0, ..., 1]), 1e-8)

    def test_hole_and_dense_linearization(self):
        mask = np.ones((1, 6, 7), bool)
        mask[:, 2:4, 2:5] = False
        op = fixture(mask, (0, 0, 1), (0, 0, 2.))
        f, modes, _, _ = solve_modes(op, GAMMA, 5)
        matrix = np.column_stack([op.rotate(op.K @ x) for x in np.eye(2 * op.n)])
        roots = np.linalg.eigvals(matrix).imag
        reference = np.sort(roots[roots > 0])[:5] * GAMMA / (2*np.pi*MU0)
        np.testing.assert_allclose(f, reference, rtol=1e-8)
        np.testing.assert_allclose(modes[:, ~mask], 0)
        np.testing.assert_allclose(modes[..., 2], 0)
        np.testing.assert_allclose(np.linalg.norm(modes.reshape(len(f), -1), axis=1), 1)
        np.testing.assert_allclose(op.exchange @ np.ones(op.n), 0, atol=1e-13)
        self.assertAlmostEqual(op.exchange[0, 6], 1.3, places=12)
        self.assertEqual(op.exchange[0, 2], 0)

    def test_cartesian_ll_derivative_and_phase_convention(self):
        mask = np.ones((1, 5, 6), bool)
        mask[:, 2, 2:4] = False
        op = fixture(mask, (0, 0, 1), (0, 0, 2.))
        f, modes, _, _ = solve_modes(op, GAMMA, 2)

        def ll(m):
            field = np.array([0, 0, 2.]) + op.exchange @ m + op.demag(m.T).T
            return -np.cross(m, field)

        def derivative(u):
            return (ll(op.m.T + u) - ll(op.m.T - u)) / 2

        for freq, mode in zip(f, modes):
            u = mode[mask]
            actual = derivative(u.real) + 1j * derivative(u.imag)
            np.testing.assert_allclose(actual, 2j*np.pi*MU0*freq/GAMMA*u, atol=1e-8)

    def test_nonlocal_tensor_by_volume_cubature(self):
        cell = (1., 1., 1.)
        n = periodic_tensor((2, 6, 8), cell, (0, 0))
        direct = cubature_cell_pair_tensor(cell, cell, (2., 1., 1.))
        np.testing.assert_allclose(n[:, 1, 1, 2], direct, rtol=5e-7, atol=1e-12)

    def test_through_thickness_parity(self):
        n = periodic_tensor((3, 5, 6), (5e-9,)*3, (1, 1))
        np.testing.assert_allclose(n[[4, 5], 1], -n[[4, 5], -1])
        np.testing.assert_allclose(n[[3, 4], :, :, 3], 0)
        self.assertLess(n[4, 1, 0, 1], 0)
        self.assertAlmostEqual(sum(n[:3, 0, 0, 0]), 1., places=10)

    def test_rejects_non_equilibrium_and_saddle(self):
        mask = np.ones((1, 4, 4), bool)
        with self.assertRaisesRegex(ValueError, "Nonstationary"):
            solve_modes(fixture(mask, (1, 0, 0), (0.05, 1e-3, 0)), GAMMA, 1)
        with self.assertRaisesRegex(ValueError, "Unstable"):
            solve_modes(fixture(mask, (-1, 0, 0), (0.05, 0, 0)), GAMMA, 1)


if __name__ == "__main__":
    unittest.main()
