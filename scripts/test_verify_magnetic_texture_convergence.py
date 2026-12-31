"""Regression tests for the analytic FDM and Tet4/P1 convergence check."""
from pathlib import Path
import math
import sys
import unittest

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent / "analysis"))
import verify_magnetic_texture_convergence as check


class MagneticTextureConvergenceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.report = check.run()

    def test_spatial_refinement_against_analytic_topology(self):
        for backend in ("fdm", "fem_p1"):
            with self.subTest(backend=backend):
                lane = self.report["lanes"][backend]
                self.assertTrue(lane["analysis_checks_passed"], lane)
                rows = lane["spatial"]
                self.assertEqual([round(r["h_m"] / 1e-9) for r in rows], [4, 2, 1])
                for row in rows:
                    self.assertEqual(row["texture_class"], "neel_skyrmion")
                    self.assertLess(row["center_error_in_h"], 0.5)
                    self.assertLess(row["radius_relative_error"], 0.02)
                    self.assertLess(row["q_absolute_error"], 1e-3)
                for a, b in zip(rows, rows[1:]):
                    self.assertLess(b["center_error_m"], a["center_error_m"])
                    self.assertLess(b["radius_relative_error"], a["radius_relative_error"])

    def test_causal_velocity_at_common_endpoint(self):
        for backend in ("fdm", "fem_p1"):
            with self.subTest(backend=backend):
                rows = self.report["lanes"][backend]["temporal"]
                self.assertEqual([r["endpoint_s"] for r in rows], [check.VELOCITY_ENDPOINT_S] * 3)
                for row in rows:
                    self.assertEqual(row["status"], "measured")
                    self.assertLess(row["spatial_velocity_error_m_s"], 0.05)
                    self.assertAlmostEqual(row["analytic_endpoint_velocity_m_s"],
                                           check.velocity_at(check.VELOCITY_ENDPOINT_S))
                for a, b in zip(rows, rows[1:]):
                    self.assertLess(b["time_discretization_error_m_s"], a["time_discretization_error_m_s"])
                    self.assertLess(b["endpoint_velocity_error_m_s"], a["endpoint_velocity_error_m_s"])
        self.assertTrue(self.report["analysis_checks_passed"])
        self.assertFalse(any(lane["solver_convergence_verified"] for lane in self.report["lanes"].values()))

    def test_tetrahedral_mesh_covers_slab(self):
        nodes, elements = check.tet_mesh(4e-9)
        self.assertEqual(elements.shape, (6 * 14**2, 4))
        vertices = nodes[elements]
        volumes = np.abs(np.linalg.det(vertices[:, 1:] - vertices[:, :1])) / 6
        self.assertTrue(np.all(volumes > 0))
        self.assertTrue(math.isclose(float(volumes.sum()), check.DOMAIN_M**2 * 4e-9, rel_tol=1e-12))
        with self.assertRaises(ValueError):
            check.tet_mesh(3e-9)
        with self.assertRaises(ValueError):
            check.make_frames("unknown", 4e-9, (0.0,))

    def test_analytic_field_and_velocity(self):
        x, y = check.center_at(0)
        field = check.analytic_field(np.array([x, x + check.RADIUS_M]), np.array([y, y]), (x, y))
        np.testing.assert_allclose(np.linalg.norm(field, axis=-1), 1.0, atol=1e-14)
        self.assertAlmostEqual(field[0, 2], -1.0)
        self.assertAlmostEqual(field[1, 2], 0.0, places=14)
        t, epsilon = check.VELOCITY_ENDPOINT_S, 1e-15
        numerical = (check.center_at(t + epsilon)[0] - check.center_at(t - epsilon)[0]) / (2 * epsilon)
        self.assertTrue(math.isclose(numerical, check.velocity_at(t), rel_tol=1e-7))


if __name__ == "__main__":
    unittest.main()
