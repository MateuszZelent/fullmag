from __future__ import annotations

import cmath
import math
import unittest

import numpy as np

from fullmag.analysis.hbar_nep import (
    BeynContourResult,
    ComplexRectangle,
    HBARHybridOscillatorPencil,
    HBARSHLayer,
    solve_beyn_contour,
)


class HBARSHLayerTests(unittest.TestCase):
    def test_kelvin_voigt_transfer_uses_frequency_dependent_modulus(self) -> None:
        layer = HBARSHLayer(
            density_kg_m3=5170.0,
            shear_speed_m_s=3500.0,
            thickness_m=10.0e-9,
            kelvin_voigt_time_s=1.0e-10,
        )
        omega = 2.0 * math.pi * 3.2e9
        modulus = layer.density_kg_m3 * layer.shear_speed_m_s**2 * (
            1.0 + 1j * omega * layer.kelvin_voigt_time_s
        )
        q = cmath.sqrt(layer.density_kg_m3 * omega**2 / modulus)
        expected = (cmath.cos(q * layer.thickness_m), -modulus * q * cmath.sin(q * layer.thickness_m))
        actual = layer.transfer_coefficients(omega)
        np.testing.assert_allclose(actual, expected, rtol=2.0e-13, atol=1.0e-12)
        self.assertGreater(layer.shear_modulus_pa(omega).imag, 0.0)

    def test_free_and_clamped_acoustic_spacing_match_transfer_roots(self) -> None:
        density = 5170.0
        speed = 3500.0
        thickness = 500.0e-6
        for boundary, modes in (("free", (1, 2)), ("clamped", (0, 1))):
            layer = HBARSHLayer(density, speed, thickness, bottom_boundary=boundary)
            frequencies = []
            for index in modes:
                expected = layer.unloaded_acoustic_frequency_rad_s(index)
                window = ComplexRectangle(
                    expected * 0.97,
                    expected * 1.03,
                    -0.02 * expected,
                    0.02 * expected,
                )
                result = solve_beyn_contour(
                    lambda omega: np.asarray([[layer.dynamic_stiffness_pa_per_m(omega)]]),
                    window,
                    quadrature_points=96,
                )
                self.assertEqual(len(result.roots), 1, (boundary, index, result))
                self.assertLess(result.roots[0].scaled_residual, 1.0e-10)
                self.assertAlmostEqual(result.roots[0].value.real, expected, delta=expected * 1.0e-9)
                frequencies.append(result.roots[0].value.real)
            spacing = frequencies[1] - frequencies[0]
            self.assertAlmostEqual(spacing, math.pi * speed / thickness, delta=math.pi * speed / thickness * 1.0e-9)

    def test_surface_mass_adds_the_exact_areal_inertia_load(self) -> None:
        base = HBARSHLayer(5170.0, 3500.0, 500.0e-6)
        mass = 0.03
        loaded = HBARSHLayer(5170.0, 3500.0, 500.0e-6, surface_mass_kg_m2=mass)
        omega = 0.73 * math.pi * base.shear_speed_m_s / base.thickness_m
        displacement, _ = base.transfer_coefficients(omega)
        expected = -mass * omega**2 * displacement
        self.assertAlmostEqual(
            abs(
                loaded.dynamic_stiffness_pa_per_m(omega)
                - base.dynamic_stiffness_pa_per_m(omega)
                - expected
            ),
            0.0,
            delta=abs(expected) * 1.0e-12,
        )
        self.assertAlmostEqual(
            abs(loaded.impedance_pa_per_m(omega) - base.impedance_pa_per_m(omega) + mass * omega**2),
            0.0,
            delta=mass * omega**2 * 1.0e-12,
        )

    def test_hybrid_roots_match_independent_two_oscillator_oracle(self) -> None:
        layer = HBARSHLayer(5170.0, 3500.0, 500.0e-6)
        acoustic = layer.unloaded_acoustic_frequency_rad_s(1)
        coupling = 2.0e-3 * acoustic**2
        pencil = HBARHybridOscillatorPencil(
            layer=layer,
            magnetic_frequency_rad_s=acoustic,
            acoustic_mode_index=1,
            coupling_rad2_s2=coupling,
        )
        half_width = 1.0e-2 * acoustic
        result = solve_beyn_contour(
            pencil.matrix,
            ComplexRectangle(
                acoustic - half_width,
                acoustic + half_width,
                -half_width,
                half_width,
            ),
            quadrature_points=128,
        )
        self.assertIsInstance(result, BeynContourResult)
        self.assertEqual(len(result.roots), 2, result)
        oracle = sorted(
            (
                math.sqrt(acoustic**2 + coupling),
                math.sqrt(acoustic**2 - coupling),
            )
        )
        computed = [root.value.real for root in result.roots]
        for value in computed:
            self.assertGreater(value, 0.0)
        for actual, expected in zip(computed, oracle):
            self.assertAlmostEqual(actual, expected, delta=expected * 2.0e-4)
        for root in result.roots:
            self.assertLess(root.scaled_residual, 1.0e-9)
            self.assertAlmostEqual(root.value.imag, 0.0, delta=acoustic * 1.0e-9)

    def test_coupling_rejects_the_neighboring_acoustic_branch(self) -> None:
        for k_parallel in (0.0, 7.0e3):
            layer = HBARSHLayer(5170.0, 3500.0, 500.0e-6, parallel_wave_number_rad_m=k_parallel)
            first = layer.unloaded_acoustic_frequency_rad_s(1)
            second = layer.unloaded_acoustic_frequency_rad_s(2)
            coupled = HBARHybridOscillatorPencil(layer, second, 1, 2.0e-3 * first**2)
            uncoupled = HBARHybridOscillatorPencil(layer, second, 1, 0.0)
            for sign in (-1, 1):
                with self.subTest(k_parallel=k_parallel, sign=sign):
                    self.assertTrue(np.all(np.isfinite(coupled.matrix(sign * first))))
                    self.assertTrue(np.all(np.isfinite(uncoupled.matrix(sign * second))))
                    center = sign * second
                    width = 0.01 * second
                    window = ComplexRectangle(center - width, center + width, -width, width)
                    with self.assertRaisesRegex(ValueError, "acoustic branch"):
                        solve_beyn_contour(coupled.matrix, window)

    def test_hybrid_acoustic_slope_normalization_includes_sheet_mass(self) -> None:
        layer = HBARSHLayer(5170.0, 3500.0, 500.0e-6, surface_mass_kg_m2=0.03)
        acoustic = layer.unloaded_acoustic_frequency_rad_s(1)
        pencil = HBARHybridOscillatorPencil(layer, acoustic, 1, 0.0)
        step = acoustic * 1.0e-5
        derivative = (
            pencil.matrix(acoustic + step)[1, 1]
            - pencil.matrix(acoustic - step)[1, 1]
        ) / (2.0 * step)
        self.assertAlmostEqual(derivative.real / (-2.0 * acoustic), 1.0, delta=1.0e-9)
        self.assertAlmostEqual(derivative.imag, 0.0, delta=acoustic * 1.0e-10)

    def test_transfer_form_has_no_impedance_pole_root_artifact(self) -> None:
        layer = HBARSHLayer(5170.0, 3500.0, 500.0e-6)
        impedance_pole = math.pi * layer.shear_speed_m_s / (2.0 * layer.thickness_m)
        displacement, traction = layer.transfer_coefficients(impedance_pole)
        self.assertLess(abs(displacement), 1.0e-12)
        self.assertGreater(abs(traction), 0.0)
        self.assertTrue(math.isfinite(layer.dynamic_stiffness_pa_per_m(impedance_pole).real))
        with self.assertRaisesRegex(ZeroDivisionError, "transfer-form"):
            layer.impedance_pa_per_m(impedance_pole)

        pencil = HBARHybridOscillatorPencil(
            layer=layer,
            magnetic_frequency_rad_s=3.0 * impedance_pole,
            acoustic_mode_index=1,
            coupling_rad2_s2=0.0,
        )
        window = ComplexRectangle(
            0.9 * impedance_pole,
            1.1 * impedance_pole,
            -0.1 * impedance_pole,
            0.1 * impedance_pole,
        )
        self.assertGreater(np.linalg.svd(pencil.matrix(impedance_pole), compute_uv=False)[-1], 0.0)
        result = solve_beyn_contour(pencil.matrix, window, quadrature_points=96)
        self.assertEqual(result.roots, ())

    def test_kelvin_voigt_roots_decay_with_positive_imaginary_frequency(self) -> None:
        tau = 1.0e-10
        layer = HBARSHLayer(5170.0, 3500.0, 500.0e-6, kelvin_voigt_time_s=tau)
        lossless = layer.unloaded_acoustic_frequency_rad_s(1)
        expected_roots = np.roots([1.0, -1j * tau * lossless**2, -lossless**2])
        expected = max(expected_roots, key=lambda root: root.real)
        result = solve_beyn_contour(
            lambda omega: np.asarray([[layer.dynamic_stiffness_pa_per_m(omega)]]),
            ComplexRectangle(
                lossless * 0.97,
                lossless * 1.03,
                0.0,
                lossless * 0.02,
            ),
            quadrature_points=96,
        )
        self.assertEqual(len(result.roots), 1, result)
        root = result.roots[0]
        self.assertGreater(root.value.imag, 0.0)
        self.assertAlmostEqual(root.value.real, expected.real, delta=lossless * 1.0e-8)
        self.assertAlmostEqual(root.value.imag, expected.imag, delta=lossless * 1.0e-8)

    def test_general_matrix_nep_recovers_exact_complex_roots(self) -> None:
        expected = (0.8 + 0.15j, 1.3 + 0.35j)

        def diagonal_nep(value: complex) -> np.ndarray:
            return np.diag([value - expected[0], value - expected[1]])

        result = solve_beyn_contour(
            diagonal_nep,
            ComplexRectangle(0.5, 1.6, 0.0, 0.6),
            quadrature_points=64,
        )
        self.assertEqual(len(result.roots), 2, result)
        np.testing.assert_allclose([root.value for root in result.roots], expected, rtol=1.0e-10, atol=1.0e-10)
        self.assertTrue(all(root.scaled_residual <= 1.0e-9 for root in result.roots))

    def test_holomorphic_root_is_invariant_to_global_matrix_scale(self) -> None:
        expected = 0.13 + 0.07j
        contour = ComplexRectangle(-0.7, 0.8, -0.4, 0.4)
        for scale in (1.0, 1.0e-16, 1.0e16):
            with self.subTest(scale=scale):
                result = solve_beyn_contour(
                    lambda value: np.array([[scale * (np.exp(value) - np.exp(expected))]]),
                    contour,
                    quadrature_points=8,
                    residual_tolerance=1.0e-12,
                )
                self.assertEqual(result.contour_rank, 1)
                self.assertEqual(len(result.roots), 1, result)
                self.assertAlmostEqual(result.roots[0].value, expected, delta=1.0e-12)
                self.assertLessEqual(result.roots[0].scaled_residual, 1.0e-12)

    def test_rectangle_quadrature_nodes_lie_on_all_four_sides(self) -> None:
        contour = ComplexRectangle(-2.0, 3.0, -1.0, 4.0)
        nodes, weights = contour.midpoint_contour(64)
        self.assertEqual(len(nodes), 64)
        self.assertTrue(
            all(
                math.isclose(node.real, contour.real_min)
                or math.isclose(node.real, contour.real_max)
                or math.isclose(node.imag, contour.imag_min)
                or math.isclose(node.imag, contour.imag_max)
                for node in nodes
            )
        )
        self.assertAlmostEqual(sum(weights).real, 0.0, delta=1.0e-14)
        self.assertAlmostEqual(sum(weights).imag, 0.0, delta=1.0e-14)
        self.assertTrue(contour.contains(complex(contour.real_min, contour.imag_min)))
        with self.assertRaisesRegex(ValueError, "divisible by 4"):
            contour.midpoint_contour(10)

    def test_layer_and_contour_reject_invalid_contracts(self) -> None:
        with self.assertRaisesRegex(ValueError, "density_kg_m3"):
            HBARSHLayer(0.0, 3500.0, 500.0e-6)
        with self.assertRaisesRegex(ValueError, "surface_mass_kg_m2"):
            HBARSHLayer(5170.0, 3500.0, 500.0e-6, surface_mass_kg_m2=-1.0)
        with self.assertRaisesRegex(ValueError, "positive width and height"):
            ComplexRectangle(1.0, 1.0, -1.0, 1.0)
        clamped = HBARSHLayer(5170.0, 3500.0, 500.0e-6, bottom_boundary="clamped")
        with self.assertRaisesRegex(ValueError, "requires bottom_boundary='free'"):
            HBARHybridOscillatorPencil(clamped, 1.0e7, 0, 1.0e10)

    def test_clamped_backing_has_positive_stiffness_and_passive_loading(self) -> None:
        density = 5170.0
        speed = 3500.0
        thickness = 500.0e-6
        unloaded = HBARSHLayer(density, speed, thickness, bottom_boundary="clamped")
        unloaded_frequency = unloaded.unloaded_acoustic_frequency_rad_s(0)
        static = density * speed**2 / thickness
        self.assertAlmostEqual(unloaded.impedance_pa_per_m(0.0).real / static, 1.0, delta=1.0e-14)

        mass = 0.03
        loaded = HBARSHLayer(
            density, speed, thickness, surface_mass_kg_m2=mass, bottom_boundary="clamped",
        )
        contour = ComplexRectangle(
            0.9 * unloaded_frequency,
            1.1 * unloaded_frequency,
            -0.02 * unloaded_frequency,
            0.02 * unloaded_frequency,
        )
        result = solve_beyn_contour(
            lambda omega: np.asarray([[loaded.dynamic_stiffness_pa_per_m(omega)]]),
            contour,
            quadrature_points=96,
        )
        self.assertEqual(len(result.roots), 1, result)
        root = result.roots[0].value
        self.assertLess(root.real, unloaded_frequency)
        # Exact fixed-free rod loaded by a sheet mass, independent of the transfer code.
        q = root / speed
        self.assertLess(abs(1.0 / cmath.tan(q * thickness) - mass * q / density), 2.0e-9)

        lossy = HBARSHLayer(
            density, speed, thickness, kelvin_voigt_time_s=1.0e-10,
            bottom_boundary="clamped",
        )
        self.assertGreater(lossy.impedance_pa_per_m(0.7 * unloaded_frequency).imag, 0.0)

    def test_contour_solver_rejects_near_singular_nonroot_without_modal_slope(self) -> None:
        center = 1.0e9
        contour = ComplexRectangle(center - 1.0e7, center + 1.0e7, -1.0e7, 1.0e7)

        def no_root(omega: complex) -> np.ndarray:
            z = (omega - center) / 1.0e7
            return np.diag([8.0e-11, 1.0 + 0.1 * z**3])

        result = solve_beyn_contour(
            no_root, contour, quadrature_points=64, residual_tolerance=1.0e-10,
        )
        self.assertEqual(result.roots, ())

    def test_close_independent_roots_survive_contour_rescaling(self) -> None:
        expected = np.asarray([1.0e9, 1.0e9 + 50.0])

        def diagonal_nep(omega: complex) -> np.ndarray:
            return np.diag([omega - expected[0], omega - expected[1]])

        for half_width in (1.0e6, 1.0e9):
            with self.subTest(half_width=half_width):
                result = solve_beyn_contour(
                    diagonal_nep,
                    ComplexRectangle(
                        1.0e9 - half_width,
                        1.0e9 + half_width,
                        -half_width,
                        half_width,
                    ),
                    quadrature_points=64,
                )
                self.assertEqual(len(result.roots), 2, result)
                np.testing.assert_allclose(
                    [root.value.real for root in result.roots], expected,
                    rtol=0.0, atol=1.0e-3,
                )

    def test_shifted_exponential_has_no_contour_root(self) -> None:
        for center in (0.0, 1.0e9):
            with self.subTest(center=center):
                window = ComplexRectangle(center - 1.0, center + 1.0, -1.0, 1.0)
                result = solve_beyn_contour(
                    lambda z: np.array([[np.exp(12.0 * (z - center))]]),
                    window,
                    residual_tolerance=1.0e-10,
                )
                self.assertEqual(result.roots, ())

    def test_default_probes_recover_more_than_sixteen_independent_roots(self) -> None:
        expected = np.linspace(-0.8, 0.8, 17)
        window = ComplexRectangle(-1.0, 1.0, -1.0, 1.0)
        result = solve_beyn_contour(lambda z: np.diag(z - expected), window)
        self.assertEqual(result.contour_rank, len(expected))
        np.testing.assert_allclose([r.value for r in result.roots], expected, rtol=0.0, atol=1e-9)

    def test_independent_equation_scaling_preserves_both_modes(self) -> None:
        window = ComplexRectangle(-1.0, 1.0, -1.0, 1.0)
        mix = np.array([[1.0, -1.0], [1.0, 1.0]])
        for scale in (1.0e-16, 1.0e16):
            units = np.diag([scale, 1.0])
            for side in ("rows", "columns"):
                with self.subTest(scale=scale, side=side):
                    def pencil(z):
                        diagonal = np.diag([z - 0.2, z + 0.2])
                        if side == "rows":
                            return units @ mix @ diagonal
                        return diagonal @ mix @ units

                    result = solve_beyn_contour(pencil, window)
                    self.assertEqual(result.contour_rank, 2)
                    np.testing.assert_allclose(
                        [r.value for r in result.roots], [-0.2, 0.2], rtol=0.0, atol=1.0e-10,
                    )

    def test_weak_hbar_doublet_survives_window_and_quadrature_changes(self) -> None:
        layer = HBARSHLayer(5170.0, 3500.0, 500.0e-6)
        omega = layer.unloaded_acoustic_frequency_rad_s(1)
        coupling = 1.0e-9 * omega**2
        pencil = HBARHybridOscillatorPencil(layer, omega, 1, coupling)
        # Both diagonals have slope -2 omega at degeneracy. Check the
        # splitting itself, not just the frequencies relative to the carrier.
        expected = coupling / (2.0 * omega)
        for width in (0.01 * omega, 0.1 * omega):
            window = ComplexRectangle(omega - width, omega + width, -width, width)
            for points in (64, 128):
                with self.subTest(width=width, points=points):
                    result = solve_beyn_contour(pencil.matrix, window, quadrature_points=points)
                    self.assertEqual(len(result.roots), 2)
                    np.testing.assert_allclose(
                        [r.value - omega for r in result.roots], [-expected, expected],
                        rtol=0.0, atol=16 * np.spacing(omega),
                    )

    def test_refiner_rejects_matrix_shape_change(self) -> None:
        contour = ComplexRectangle(-1.0, 1.0, -1.0, 1.0)

        def changing_shape(omega: complex) -> np.ndarray:
            if contour.real_min < omega.real < contour.real_max and contour.imag_min < omega.imag < contour.imag_max:
                return np.eye(2, dtype=np.complex128) * (omega - 0.1)
            return np.asarray([[omega - 0.1]])

        with self.assertRaisesRegex(ValueError, "matrix_function changed its matrix shape"):
            solve_beyn_contour(changing_shape, contour, quadrature_points=64)


if __name__ == "__main__":
    unittest.main()
