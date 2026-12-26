"""Lightweight checks for the CPU benchmark. These tests run without a solver binary."""
from pathlib import Path
import tempfile
import unittest

import numpy as np

import quadratic_reference as ref
from quadratic_fixture import prepare


class QuadraticReferenceTests(unittest.TestCase):
    def test_rf_handoff_requires_the_measured_bound_for_this_state(self):
        from validate_quadratic_response import verify_handoff

        key = "sha256:" + "b" * 64
        plan = {"mapped_uniform_handoff_sha256": key}
        proof = dict(handoff_sha256=key, max_torque_apm=0.001, poisson_upper_apm=0.002,
                     exchange_discrepancy_apm=0.001, upper_apm=0.003)

        def validate(**changes):
            return verify_handoff({"mapped_equilibrium": {**proof, **changes}}, plan)

        self.assertEqual(validate(), 0.003)
        for change in (dict(handoff_sha256="stale"), dict(max_torque_apm=0.0025),
                       dict(exchange_discrepancy_apm=0.00101), dict(upper_apm=0.0031),
                       dict(poisson_upper_apm=float("nan")), dict(max_torque_apm=-1.)):
            with self.assertRaises(ValueError):
                validate(**change)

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
            script, _ = prepare(Path(name), "shell", 2, coupled=True)
            self.assertIn('solver_preconditioner="bernstein_poisson"', script.read_text())
            with self.assertRaises(ValueError):
                prepare(Path(name), "shell", 1, coupled=True)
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

        mixed = dict(record, requested_solver_preconditioner="bernstein_poisson",
                     resolved_solver_preconditioner="bernstein_poisson_right",
                     bernstein_poisson_free_dofs=225, bernstein_poisson_coarse_dofs=16,
                     bernstein_poisson_workspace_bytes=46080)
        self.assertEqual(check_two_level(mixed, coupled=True), 7)
        for key in ("bernstein_poisson_free_dofs", "bernstein_poisson_coarse_dofs",
                    "bernstein_poisson_workspace_bytes"):
            with self.assertRaises(ValueError):
                check_two_level({**mixed, key: 0}, coupled=True)
        with self.assertRaises(ValueError):
            check_two_level(record, coupled=True)

    def test_moment_residual_requires_an_actual_poisson_count_and_consistent_norms(self):
        from validate_quadratic_response import moment_residual
        metric = dict(schema_version="fullmag.fem.frequency_response_moment_residual.v1",
                      frequency_index=0, frequency_hz=14.263e9, accepted=True,
                      weight_source="control_moments_am2", dynamic_demag_apply_count=12,
                      dynamic_poisson_apply_count=12, rhs_w_norm=2., residual_w_norm=3e-10,
                      relative_residual_w_norm=1.5e-10)
        self.assertEqual(moment_residual(metric)["dynamic_poisson_applies"], 12)
        for key, wrong in (("relative_residual_w_norm", 1.5e-12), ("accepted", False),
                           ("dynamic_poisson_apply_count", 0), ("dynamic_demag_apply_count", 10),
                           ("rhs_w_norm", float("inf")), ("weight_source", "unit")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                moment_residual({**metric, key: wrong})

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

    def test_native_rf_volumes_have_the_right_distribution_and_map(self):
        from validate_quadratic_response import coefficient_map, rf_volumes

        for case in ("ball", "shell"):
            grid = ref.grid(case)
            volume = ref.volume_by_faces(*grid[:3])
            for order in (1, 2):
                with self.subTest(case=case, order=order):
                    weights, ids = ref.integrate(case, order, 5)[:2]
                    mask, active, fingerprint = coefficient_map(grid, order)
                    native = weights[np.searchsorted(ids, active)]
                    record = dict(
                        schema_version="fullmag.fem.frequency_response_magnetic_volumes.v1",
                        topology_fingerprint="fixture", magnetization_order=order,
                        coefficient_map_sha256=fingerprint,
                        magnetic_node_indices=np.flatnonzero(mask).tolist(),
                        volumes_m3=native.tolist(),
                    )

                    def validate(**changes):
                        return rf_volumes({**record, **changes}, "fixture", order, fingerprint,
                                          mask, np.argsort(active), weights, volume)

                    self.assertLessEqual(validate()["max_rf_weight_relative"], 1e-12)
                    if case == "ball":
                        # All 20 magnetic cells are congruent. Dividing their
                        # volumes equally between controls gives the correct
                        # total even though the Q2 Jacobian is not constant.
                        _, tet, nt, _ = grid
                        local = tet[:nt, :4 if order == 1 else 10]
                        split = np.bincount(local.ravel())[active] * (volume / local.size)
                        self.assertLess(abs(split.sum()/volume - 1), 1e-12)
                        with self.assertRaisesRegex(ValueError, "RF weight"):
                            validate(volumes_m3=split.tolist())
                    # Also reject a small conservative transfer in either mesh.
                    bad = native.copy()
                    shift = 2e-10 * min(bad[:2])
                    bad[0] += shift
                    bad[1] -= shift
                    self.assertLess(abs(bad.sum()/volume - 1), 1e-12)
                    with self.assertRaisesRegex(ValueError, "RF weight"):
                        validate(volumes_m3=bad.tolist())
                    for change in (
                        dict(volumes_m3=[0.] + native[1:].tolist()),
                        dict(volumes_m3=[np.nan] + native[1:].tolist()),
                        dict(volumes_m3=native[:-1].tolist()),
                        dict(magnetic_node_indices=record["magnetic_node_indices"][::-1]),
                        dict(coefficient_map_sha256="stale"),
                        dict(topology_fingerprint="different"),
                    ):
                        with self.assertRaises(ValueError):
                            validate(**change)

    def test_volume_from_zeeman_energy_requires_a_consistent_uniform_moment(self):
        from validate_quadratic_response import relax_volume

        plan = dict(material=dict(saturation_magnetisation=ref.Ms),
                    external_field=[0.8 / ref.mu, 0., 0.])
        m = np.array([[1., 0., 0.], [0.8, 0.6, 0.]])
        weights = np.array([1., 3.]) * 1e-23
        volume = 4e-23
        energy = -ref.Ms * 0.8 * (1. + 3.*0.8) * 1e-23
        terminal = dict(mx=0.85, my=0.45, mz=0., e_ext=energy, e_drive=0.)
        result = relax_volume(plan, terminal, m, weights, volume)
        self.assertLess(abs(result["native_relax_volume_m3"]/volume - 1), 1e-12)
        for change in (dict(e_ext=energy * (1. + 2e-12)), dict(mx=0.), dict(my=0.44),
                       dict(e_ext=np.nan), dict(e_drive=energy)):
            with self.assertRaises(ValueError):
                relax_volume(plan, {**terminal, **change}, m, weights, volume)
        with self.assertRaises(ValueError):
            relax_volume({**plan, "ms_element_field": [ref.Ms, 2*ref.Ms]},
                         terminal, m, weights, volume)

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
