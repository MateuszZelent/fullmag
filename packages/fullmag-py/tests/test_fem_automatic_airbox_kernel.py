from __future__ import annotations

import itertools
import json
import unittest

import numpy as np

from fullmag.meshing._airbox_extent import _solve_harmonic, choose_airbox
from fullmag.meshing._magnetostatic_reference import MagnetostaticReference


def cube_mesh(center=(0.0, 0.0, 0.0), side=1.0):
    local = np.asarray(
        [[x, y, z] for x in (-0.5, 0.5) for y in (-0.5, 0.5) for z in (-0.5, 0.5)],
        dtype=np.float64,
    ) * side
    center_array = np.asarray(center, dtype=np.float64)
    points = local + center_array
    indices = {tuple(point): index for index, point in enumerate(local)}
    tetrahedra = []
    for permutation in itertools.permutations(range(3)):
        corner = [-0.5 * side] * 3
        tet = [indices[tuple(corner)]]
        for axis in permutation:
            corner = corner.copy()
            corner[axis] = 0.5 * side
            tet.append(indices[tuple(corner)])
        tetrahedra.append(tet)
    return points, np.asarray(tetrahedra, dtype=np.int64)


def icosahedral_sphere_mesh():
    golden = (1.0 + np.sqrt(5.0)) / 2.0
    surface = []
    for a in (-1.0, 1.0):
        for b in (-golden, golden):
            surface.append((0.0, a, b))
    for a in (-1.0, 1.0):
        for b in (-golden, golden):
            surface.append((a, b, 0.0))
    for a in (-golden, golden):
        for b in (-1.0, 1.0):
            surface.append((a, 0.0, b))
    surface = np.asarray(surface, dtype=np.float64)
    surface /= np.linalg.norm(surface[0])
    edge = min(
        np.linalg.norm(surface[i] - surface[j])
        for i, j in itertools.combinations(range(surface.shape[0]), 2)
    )
    faces = []
    for tri in itertools.combinations(range(surface.shape[0]), 3):
        lengths = [
            np.linalg.norm(surface[tri[i]] - surface[tri[j]])
            for i, j in ((0, 1), (0, 2), (1, 2))
        ]
        if max(abs(length - edge) for length in lengths) < 1.0e-10:
            faces.append(tri)
    points = np.vstack((np.zeros((1, 3)), surface))
    tetrahedra = np.asarray([[0, *(vertex + 1 for vertex in face)] for face in faces])
    return points, tetrahedra


class MagnetostaticReferenceTests(unittest.TestCase):
    def test_uniform_prism_center_has_expected_vector_field(self):
        points, tetrahedra = cube_mesh()
        magnetization = np.tile([0.0, 0.0, 900_000.0], (points.shape[0], 1))
        reference = MagnetostaticReference(points, tetrahedra, magnetization)
        self.assertEqual(reference.face_count, 12)  # paired zero-charge interior faces were removed
        phi, field = reference.sample([[0.0, 0.0, 0.0]], quadrature=16)
        np.testing.assert_allclose(phi, [0.0], atol=1.0e-9)
        np.testing.assert_allclose(field[0], [0.0, 0.0, -300_000.0], atol=1.0e-5)

    def test_icosahedral_sphere_surrogate_center_and_dipole_scale(self):
        points, tetrahedra = icosahedral_sphere_mesh()
        magnetization = np.tile([0.0, 0.0, 600_000.0], (points.shape[0], 1))
        reference = MagnetostaticReference(points, tetrahedra, magnetization)
        _, center_field = reference.sample([[0.0, 0.0, 0.0]], quadrature=16)
        np.testing.assert_allclose(center_field[0], [0.0, 0.0, -200_000.0], rtol=2e-9, atol=1e-5)

        radius_m = 20.0
        phi, field = reference.sample([[0.0, 0.0, radius_m]], quadrature=16)
        moment = 600_000.0 * float(np.sum(reference.tetrahedron_volumes_m3))
        expected_phi = moment / (4.0 * np.pi * radius_m**2)
        expected_hz = 2.0 * moment / (4.0 * np.pi * radius_m**3)
        self.assertAlmostEqual(phi[0], expected_phi, delta=expected_phi * 1.0e-7)
        self.assertAlmostEqual(field[0, 2], expected_hz, delta=expected_hz * 1.0e-7)
        np.testing.assert_allclose(field[0, :2], [0.0, 0.0], atol=1e-8)

    def test_shared_face_jump_survives_coplanar_pair_compaction(self):
        left_points, left_tets = cube_mesh(center=(-0.5, 0.0, 0.0))
        right_points, right_tets = cube_mesh(center=(0.5, 0.0, 0.0))
        points = np.vstack((left_points, right_points))
        tetrahedra = np.vstack((left_tets, right_tets + left_points.shape[0]))
        magnetization = np.vstack(
            (
                np.tile([1_000_000.0, 0.0, 0.0], (left_points.shape[0], 1)),
                np.zeros((right_points.shape[0], 3)),
            )
        )
        reference = MagnetostaticReference(points, tetrahedra, magnetization)
        probes = np.asarray([[-1.0e-5, 0.23, 0.17], [0.0, 0.23, 0.17], [1.0e-5, 0.23, 0.17]])
        _, field = reference.sample(probes, quadrature=16)
        self.assertAlmostEqual(field[2, 0] - field[0, 0], 1_000_000.0, delta=50.0)
        np.testing.assert_allclose(field[1], 0.5 * (field[0] + field[2]), atol=1.0)

    def test_antiparallel_sources_cancel_in_gap_without_erasing_local_field(self):
        left_points, left_tets = cube_mesh(center=(-1.0, 0.0, 0.0))
        right_points, right_tets = cube_mesh(center=(1.0, 0.0, 0.0))
        points = np.vstack((left_points, right_points))
        tetrahedra = np.vstack((left_tets, right_tets + left_points.shape[0]))
        magnetization = np.vstack(
            (
                np.tile([0.0, 0.0, 1_000_000.0], (left_points.shape[0], 1)),
                np.tile([0.0, 0.0, -1_000_000.0], (right_points.shape[0], 1)),
            )
        )
        reference = MagnetostaticReference(points, tetrahedra, magnetization)
        _, field = reference.sample([[0.0, 0.0, 0.0], [-1.0, 0.0, 0.0]], quadrature=12)
        self.assertLess(np.linalg.norm(field[0]), 1.0e-7 * 1_000_000.0)
        self.assertGreater(abs(field[1, 2]), 0.25 * 1_000_000.0)

    def test_p1_volume_charge_and_local_magnetization_shape(self):
        points = np.asarray([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
        tetrahedra = np.asarray([[0, 1, 2, 3]])
        nodal = np.zeros((4, 3))
        nodal[:, 0] = 2.0 * points[:, 0]
        local = nodal[tetrahedra]
        nodal_reference = MagnetostaticReference(points, tetrahedra, nodal)
        local_reference = MagnetostaticReference(points, tetrahedra, local)
        self.assertAlmostEqual(nodal_reference.volume_charge_Apm2[0], -2.0)
        np.testing.assert_allclose(
            nodal_reference.sample([[10.0, 0.0, 0.0]], quadrature=12)[0],
            local_reference.sample([[10.0, 0.0, 0.0]], quadrature=12)[0],
            rtol=1e-13,
            atol=0.0,
        )
        phi, field = nodal_reference.sample([[10_000.0, 0.0, 0.0]], quadrature=12)
        dipole_moment = 2.0 * (1.0 / 6.0) * 0.25
        expected_phi = dipole_moment / (4.0 * np.pi * 10_000.0**2)
        expected_h = 2.0 * dipole_moment / (4.0 * np.pi * 10_000.0**3)
        self.assertAlmostEqual(phi[0], expected_phi, delta=expected_phi * 2.0e-4)
        self.assertAlmostEqual(field[0, 0], expected_h, delta=expected_h * 2.0e-4)

    def test_source_budget_is_checked_before_integration(self):
        points, tetrahedra = cube_mesh()
        reference = MagnetostaticReference(
            points,
            tetrahedra,
            np.tile([0.0, 0.0, 1.0], (points.shape[0], 1)),
            source_budget=1,
        )
        with self.assertRaisesRegex(ValueError, "source_budget exceeded"):
            reference.sample([[4.0, 4.0, 4.0]], quadrature=6)


class _LinearReference:
    def __init__(self):
        self.points_m = np.asarray([[-0.5, -0.1, -0.05], [0.5, 0.1, 0.05]])
        self.gradient = np.asarray([120.0, -70.0, 210.0])

    def sample(self, points_m, quadrature=None):
        del quadrature
        points = np.asarray(points_m, dtype=np.float64)
        potential = -(0.04 + points @ self.gradient)
        field = np.broadcast_to(self.gradient, points.shape).copy()
        return potential, field


class AirboxExtentTests(unittest.TestCase):
    def test_all_boundary_faces_contribute_at_edges_and_corners(self):
        reference = _LinearReference()
        bounds = (np.array([-0.65, -0.25, -0.20]), np.array([0.65, 0.25, 0.20]))
        counts = np.array([11, 7, 5])
        for boundary, beta in (("dirichlet", None), ("robin", 4.0 / 1.30)):
            with self.subTest(boundary=boundary):
                gradient, info = _solve_harmonic(reference, bounds, counts, boundary, beta)
                self.assertTrue(info["converged"])
                # The correction cancels this affine open potential exactly.
                expected = np.broadcast_to(reference.gradient[:, None, None, None], gradient.shape)
                np.testing.assert_allclose(gradient, expected, rtol=1e-8, atol=1e-7)

    def test_dirichlet_and_robin_use_actual_manufactured_boundary_data(self):
        reference = _LinearReference()
        probes = {"roi": np.asarray([[0.0, 0.0, 0.0], [0.08, 0.02, -0.01]])}
        bounds = (reference.points_m[0], reference.points_m[1])
        fixed_bounds = ([-0.65, -0.25, -0.20], [0.65, 0.25, 0.20])
        expected = float(np.linalg.norm(reference.gradient))
        for boundary in ("dirichlet", "robin"):
            with self.subTest(boundary=boundary):
                result = choose_airbox(
                    reference,
                    bounds,
                    probes,
                    fixed_bounds_m=fixed_bounds,
                    boundary=boundary,
                    field_atol=1.0e6,
                    field_rtol=0.0,
                    max_dofs=20_000,
                )
                self.assertTrue(result.report["converged"])
                roi_error = result.report["candidates"][0]["roi_errors"]["roi"]
                self.assertAlmostEqual(roi_error["rms_Apm"], expected, delta=expected * 0.015)
                self.assertTrue(roi_error["passed"])
                self.assertEqual(json.loads(result.report_json)["status"], "converged")
                if boundary == "dirichlet":
                    self.assertIsNone(result.report["selected_beta_per_m"])
                else:
                    lengths = result.bounds_m[1] - result.bounds_m[0]
                    self.assertAlmostEqual(result.report["selected_beta_per_m"], 4.0 / np.max(lengths))

    def test_auto_stops_after_first_passing_box_and_adapts_spacing_to_budget(self):
        reference = _LinearReference()
        reference.gradient[:] = 0.0
        probes = {"zero": np.asarray([[0.0, 0.0, 0.0]])}
        result = choose_airbox(
            reference,
            (reference.points_m[0], reference.points_m[1]),
            probes,
            padding_m=0.2,
            field_atol=1.0,
            field_rtol=0.0,
            max_dofs=5_000,
        )
        self.assertTrue(result.report["converged"])
        self.assertEqual(len(result.report["candidates"]), 1)
        self.assertTrue(result.report["candidates"][0]["spacing_adapted_to_budget"])
        self.assertLessEqual(result.report["candidates"][0]["fine_dofs"], 5_000)

    def test_budget_exhaustion_is_reported_as_nonconvergence(self):
        reference = _LinearReference()
        result = choose_airbox(
            reference,
            (reference.points_m[0], reference.points_m[1]),
            {"roi": np.asarray([[0.0, 0.0, 0.0]])},
            padding_m=0.2,
            max_dofs=8,
        )
        self.assertFalse(result.report["converged"])
        self.assertEqual(result.report["status"], "budget_exceeded")
        self.assertEqual(result.report["candidates"][0]["budget_reason"], "max_dofs")

    def test_real_magnetostatic_source_can_supply_dirichlet_and_robin_traces(self):
        side = 1.0e-9
        points, tetrahedra = cube_mesh(side=side)
        magnetization = np.tile([0.0, 0.0, 800_000.0], (points.shape[0], 1))
        reference = MagnetostaticReference(points, tetrahedra, magnetization)
        probes = {"body": np.asarray([[0.0, 0.0, 0.0]])}
        fixed = ([-0.7 * side] * 3, [0.7 * side] * 3)
        for boundary in ("dirichlet", "robin"):
            with self.subTest(boundary=boundary):
                result = choose_airbox(
                    reference,
                    (np.min(points, axis=0), np.max(points, axis=0)),
                    probes,
                    fixed_bounds_m=fixed,
                    boundary=boundary,
                    field_atol=1.0e8,
                    field_rtol=0.0,
                    max_dofs=50_000,
                )
                self.assertTrue(result.report["converged"])
                error = result.report["candidates"][0]["roi_errors"]["body"]
                self.assertTrue(np.isfinite(error["rms_Apm"]))
                self.assertTrue(np.isfinite(error["discretization_rms_Apm"]))


if __name__ == "__main__":
    unittest.main()
