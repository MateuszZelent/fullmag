"""Lightweight checks for the CPU benchmark. These tests run without a solver binary."""
from pathlib import Path
import tempfile
import unittest

import numpy as np

import quadratic_reference as ref
from quadratic_fixture import prepare


class QuadraticReferenceTests(unittest.TestCase):
    def test_frozen_magnetic_volume_and_interface_counts(self):
        with tempfile.TemporaryDirectory() as name:
            for case, volume, outer, interface in (
                ("ball", 1.371348588959331e-23, 20, 20),
                ("shell", 1.979184041497888e-22, 156, 28),
            ):
                for order in (1, 2):
                    with self.subTest(case=case, order=order):
                        script, evidence = prepare(Path(name), case, order)
                        self.assertLess(abs(evidence["magnetic_volume_m3"]/volume - 1), 1e-12)
                        self.assertEqual(evidence["outer_faces"], outer)
                        self.assertEqual(evidence["interface_faces"], interface)
                        self.assertFalse(script.with_suffix(".zarr").exists())
            prepare(Path(name), "shell", 2, two_level=True)
            with self.assertRaises(ValueError):
                prepare(Path(name), "shell", 1, two_level=True)

    def test_execution_receipt_cannot_claim_a_different_or_unused_coarse_operator(self):
        from run_quadratic_response import check_two_level
        record = dict(
            requested_solver_preconditioner="bernstein_two_level",
            resolved_solver_preconditioner="bernstein_p2_p1_gs_right",
            preconditioning_side="right",
            krylov_preconditioner_applied=True,
            krylov_preconditioner_setup_status="ok",
            right_preconditioner_apply_count=7,
            bernstein_coarse_vertices=16,
            bernstein_active_edges=47,
        )
        self.assertEqual(check_two_level(record), 7)
        for key, wrong in (
            ("bernstein_active_edges", 46), ("right_preconditioner_apply_count", 0),
            ("preconditioning_side", "left"), ("resolved_solver_preconditioner", "auto"),
        ):
            with self.subTest(key=key), self.assertRaises(ValueError):
                check_two_level({**record, key: wrong})

    def test_native_map_is_a_permutation_on_magnetic_coefficients_only(self):
        from validate_quadratic_response import coefficient_map
        for case in ("ball", "shell"):
            grid = ref.grid(case)
            _, cells, nt, edges = grid
            for order in (1, 2):
                mask, active, fingerprint = coefficient_map(grid, order)
                expected = np.unique(cells[:nt, :4 if order == 1 else 10])
                np.testing.assert_array_equal(np.sort(active), expected)
                self.assertEqual(mask.sum(), len(expected))
                self.assertEqual(fingerprint is None, order == 1)
                if order == 2:
                    self.assertGreater(len(edges), len(expected))
                    self.assertFalse(np.array_equal(active, expected))

    def test_strong_response_and_geometry_control(self):
        for case in ("ball", "shell"):
            x, t, nt, _ = ref.grid(case)
            volume = ref.volume_by_faces(x, t, nt)
            for order in (1, 2):
                with self.subTest(case=case, order=order):
                    data = ref.integrate(case, order, 7)
                    v, active, matrix = data[:3]
                    self.assertLess(abs(v.sum()/volume - 1), 1e-12)
                    # Use a nonuniform unit field. The derivative test does
                    # not depend on the success of an equilibrium search.
                    a = 0.02 * x[active, 1] / np.max(np.abs(x[active, 1]))
                    if case == "shell":
                        a += np.pi/4
                    m = np.c_[np.cos(a), np.sin(a), np.zeros_like(a)]
                    h = ref.B0(case)
                    z, checks = ref.RF(matrix, m, h, v, finite=True)
                    self.assertLess(checks["solution_from_independent_derivative"], 1e-6)
                    self.assertLess(checks["weighted_residual"], 1e-10)
                    chords = ref.integrate(case, order, 7, flatK=True)
                    if case == "shell":
                        other, _ = ref.RF(chords[2], m, h, v)
                        self.assertGreater(np.linalg.norm(z - other) / np.linalg.norm(z), 1e-4)
                    else:
                        ratio = ref.energy(chords, m) / ref.energy(data, m)
                        self.assertGreater(abs(ratio - 1), 1e-5)


if __name__ == "__main__":
    unittest.main()
