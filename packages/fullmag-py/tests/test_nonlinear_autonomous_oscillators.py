"""Reference checks for autonomous current-controlled LLGS harmonic balance."""

from pathlib import Path
import runpy

import numpy as np
import pytest

from fullmag.analysis.nonlinear_autonomous_oscillators import (
    OrbitConvergenceError,
    SlonczewskiCPP,
    SpinHallSOT,
    _chart_differential,
    _make_tangent_frame,
    _safeguarded_newton,
    continue_autonomous_current_branch,
    solve_autonomous_current_orbit,
)

MU0 = 1.2566370614359173e-6
HBAR = 1.054571817e-34
ELEMENTARY_CHARGE = 1.602176634e-19
GAMMA0 = 2.211e5
ALPHA = 0.018
MS = 8.0e5
THICKNESS = 2.0e-9
POLARIZATION = 0.4
LAMBDA = 2.0
VOLUME = 2.0e-24


def cone_seed(theta, phase):
    seed = np.empty((len(phase), 1, 3))
    seed[:, 0, 0] = np.sin(theta) * np.cos(phase)
    seed[:, 0, 1] = np.sin(theta) * np.sin(phase)
    seed[:, 0, 2] = np.cos(theta)
    return seed


def axial_field(h0, h2, h4=0.0):
    def evaluate(m, phase):
        del phase
        field = np.zeros_like(m)
        mz = m[..., 2]
        field[..., 2] = h0 + h2 * mz + h4 * mz**2
        return field
    return evaluate


def cpp_torque(drive_weights=1.0):
    return SlonczewskiCPP(
        saturation_magnetization_a_per_m=MS,
        free_layer_thickness_m=THICKNESS,
        spin_polarization=(0.0, 0.0, -1.0),
        polarization_efficiency=POLARIZATION,
        lambda_=LAMBDA,
        drive_weights=drive_weights,
    )


def current_for_mz(mz, h0, h2, h4=0.0):
    hz = h0 + h2 * mz + h4 * mz**2
    g = POLARIZATION * LAMBDA**2 / (
        LAMBDA**2 + 1.0 - (LAMBDA**2 - 1.0) * mz
    )
    return -ALPHA * ELEMENTARY_CHARGE * MU0 * MS * THICKNESS * hz / (HBAR * g)


def current_for_cone(theta, h0, h2, h4=0.0):
    return current_for_mz(np.cos(theta), h0, h2, h4)


def solve_anchor(
    theta, current, *, h0=6.0e4, h2=4.0e4, h4=0.0,
    power_balance_rtol=1e-6,
):
    phase = 2.0 * np.pi * np.arange(64) / 64
    hz = h0 + h2 * np.cos(theta) + h4 * np.cos(theta) ** 2
    return solve_autonomous_current_orbit(
        axial_field(h0, h2, h4),
        cpp_torque(),
        seed_m=cone_seed(theta, phase),
        reference_m=[[0.0, 0.0, 1.0]],
        gamma0_m_per_a_s=GAMMA0,
        alpha=ALPHA,
        current_density_a_per_m2=current,
        frequency_seed_rad_s=GAMMA0 * hz,
        saturation_magnetization_a_per_m=MS,
        spin_volumes_m3=VOLUME,
        harmonics=1,
        power_balance_rtol=power_balance_rtol,
    )


def test_cpp_stno_oracle_has_expected_signed_current_frequency_and_power():
    theta = np.deg2rad(30.0)
    h0, h2 = 6.0e4, 4.0e4
    current = current_for_cone(theta, h0, h2)
    orbit = solve_anchor(theta, current, h0=h0, h2=h2, power_balance_rtol=1e-10)

    assert current == pytest.approx(-7.8119e9, rel=2e-5)
    assert orbit.current_density_a_per_m2 == current
    assert orbit.angular_frequency_rad_s == pytest.approx(
        GAMMA0 * (h0 + h2 * np.cos(theta)), rel=2e-10
    )
    phase = np.linspace(-0.3, 2.2 * np.pi, 137)
    expected = cone_seed(theta, phase)
    observed = orbit.magnetization(phase)
    np.testing.assert_allclose(observed, expected, rtol=0.0, atol=2e-10)
    np.testing.assert_allclose(np.linalg.norm(observed, axis=-1), 1.0, atol=2e-14)
    assert orbit.relative_llgs_residual < 1e-10
    assert orbit.projected_residual < 1e-10
    assert orbit.gilbert_work_power_w < 0.0
    assert orbit.current_work_power_w > 0.0
    assert orbit.relative_power_imbalance < 1e-9
    assert orbit.fundamental_period_verified


def test_two_independently_solved_anchors_continue_the_current_branch():
    h0, h2 = 6.0e4, 4.0e4
    theta0, theta1 = np.deg2rad([20.0, 32.0])
    current0 = current_for_cone(theta0, h0, h2)
    current1 = current_for_cone(theta1, h0, h2)
    phase = 2.0 * np.pi * np.arange(64) / 64
    branch = continue_autonomous_current_branch(
        axial_field(h0, h2),
        cpp_torque(),
        seed_m=cone_seed(theta0, phase),
        second_seed_m=cone_seed(theta1, phase + 0.7),
        reference_m=[[0.0, 0.0, 1.0]],
        gamma0_m_per_a_s=GAMMA0,
        alpha=ALPHA,
        current_density_a_per_m2=current0,
        second_current_density_a_per_m2=current1,
        frequency_seed_rad_s=GAMMA0 * (h0 + h2 * np.cos(theta0)),
        second_frequency_seed_rad_s=GAMMA0 * (h0 + h2 * np.cos(theta1)),
        saturation_magnetization_a_per_m=MS,
        spin_volumes_m3=VOLUME,
        harmonics=1,
        continuation_steps=4,
        arclength_step=0.08,
    )

    assert len(branch.points) == 6
    assert branch.points[0].current_density_a_per_m2 == current0
    assert branch.points[1].current_density_a_per_m2 == current1
    assert abs(branch.anchor_phase_shift_rad) > 0.1
    angles = [
        np.arccos(np.clip(np.mean(point.magnetization(0.0)[:, 2]), -1.0, 1.0))
        for point in branch.points
    ]
    assert np.all(np.diff(angles) > 0.0)
    assert all(point.relative_llgs_residual < 1e-8 for point in branch.points)


def test_palc_resolves_the_analytic_axisymmetric_current_fold():
    h0, h2, h4 = 6.0e4, 4.0e4, 1.0e4
    theta0, theta1 = np.deg2rad([60.0, 80.0])
    current0 = current_for_cone(theta0, h0, h2, h4)
    current1 = current_for_cone(theta1, h0, h2, h4)
    phase = 2.0 * np.pi * np.arange(64) / 64

    def continue_branch(step, count):
        return continue_autonomous_current_branch(
            axial_field(h0, h2, h4),
            cpp_torque(),
            seed_m=cone_seed(theta0, phase),
            second_seed_m=cone_seed(theta1, phase),
            reference_m=[[0.0, 0.0, 1.0]],
            gamma0_m_per_a_s=GAMMA0,
            alpha=ALPHA,
            current_density_a_per_m2=current0,
            second_current_density_a_per_m2=current1,
            frequency_seed_rad_s=GAMMA0 * (
                h0 + h2 * np.cos(theta0) + h4 * np.cos(theta0) ** 2
            ),
            second_frequency_seed_rad_s=GAMMA0 * (
                h0 + h2 * np.cos(theta1) + h4 * np.cos(theta1) ** 2
            ),
            saturation_magnetization_a_per_m=MS,
            spin_volumes_m3=VOLUME,
            harmonics=1,
            continuation_steps=count,
            arclength_step=step,
        )

    def certify_branch_and_estimate_fold(branch):
        orbit_coordinate = np.array([
            np.mean(point.magnetization(0.0)[:, 2]) for point in branch.points
        ])
        signed_currents = np.array([point.current_density_a_per_m2 for point in branch.points])
        assert np.all(np.diff(orbit_coordinate) < 0.0)
        np.testing.assert_allclose(
            signed_currents,
            current_for_mz(orbit_coordinate, h0, h2, h4),
            rtol=2e-9,
            atol=1e-6,
        )
        increments = np.diff(signed_currents)
        assert np.any(increments < 0.0)
        assert np.any(increments > 0.0)
        assert all(point.relative_llgs_residual < 1e-8 for point in branch.points)
        assert all(point.relative_power_imbalance < 1e-6 for point in branch.points)

        fold_index = int(np.argmin(signed_currents))
        assert 0 < fold_index < len(branch.points) - 1
        fit = np.polyfit(
            orbit_coordinate[fold_index - 1:fold_index + 2] - orbit_coordinate[fold_index],
            signed_currents[fold_index - 1:fold_index + 2],
            deg=2,
        )
        assert fit[0] > 0.0
        fold_mz = orbit_coordinate[fold_index] - fit[1] / (2.0 * fit[0])
        fold_current = np.polyval(fit, fold_mz - orbit_coordinate[fold_index])
        return float(fold_mz), float(fold_current)

    lambda_sq = LAMBDA**2
    current_numerator = np.polynomial.polynomial.polymul(
        [h0, h2, h4], [lambda_sq + 1.0, -(lambda_sq - 1.0)],
    )
    derivative = np.polynomial.polynomial.polyder(current_numerator)
    fold_roots = np.polynomial.polynomial.polyroots(derivative)
    physical_roots = [root.real for root in fold_roots if abs(root.imag) < 1e-12 and -1.0 < root.real < 1.0]
    assert len(physical_roots) == 1
    analytic_fold_mz = float(physical_roots[0])
    analytic_fold_current = float(current_for_mz(analytic_fold_mz, h0, h2, h4))

    coarse_fold = certify_branch_and_estimate_fold(continue_branch(0.04, 10))
    fine_fold = certify_branch_and_estimate_fold(continue_branch(0.02, 20))
    assert abs(fine_fold[0] - analytic_fold_mz) < 0.25 * abs(coarse_fold[0] - analytic_fold_mz)
    assert abs(fine_fold[1] - analytic_fold_current) < 0.25 * abs(coarse_fold[1] - analytic_fold_current)
    assert abs(fine_fold[0] - analytic_fold_mz) < 1e-3
    assert abs(fine_fold[1] - analytic_fold_current) / abs(analytic_fold_current) < 1e-5


def test_power_tolerance_drives_the_cpp_corrector_to_requested_1e_10():
    theta = np.deg2rad(30.0)
    h0, h2 = 6.0e4, 4.0e4
    current = current_for_cone(theta, h0, h2)
    orbit = solve_anchor(
        np.deg2rad(31.0), current, h0=h0, h2=h2,
        power_balance_rtol=1e-10,
    )

    assert orbit.relative_power_imbalance <= 1e-10
    phase = np.linspace(0.0, 2.0 * np.pi, 17, endpoint=False)
    np.testing.assert_allclose(
        orbit.magnetization(phase), cone_seed(theta, phase), rtol=0.0, atol=2e-9,
    )


def test_builtin_cpp_and_sot_reject_saturation_magnetization_mismatch():
    phase = 2.0 * np.pi * np.arange(64) / 64
    seed = cone_seed(np.deg2rad(30.0), phase)
    torques = (
        cpp_torque(),
        SpinHallSOT(
            saturation_magnetization_a_per_m=MS,
            free_layer_thickness_m=THICKNESS,
            spin_polarization=(0.0, 0.0, 1.0),
            damping_like_efficiency=0.2,
        ),
    )
    for torque in torques:
        with pytest.raises(ValueError, match="must match the solver value"):
            solve_autonomous_current_orbit(
                axial_field(6.0e4, 4.0e4),
                torque,
                seed_m=seed,
                reference_m=[[0.0, 0.0, 1.0]],
                gamma0_m_per_a_s=GAMMA0,
                alpha=ALPHA,
                current_density_a_per_m2=-7.8e9,
                frequency_seed_rad_s=2.1e10,
                saturation_magnetization_a_per_m=[2.0 * MS],
                spin_volumes_m3=VOLUME,
                harmonics=1,
            )


def test_stationary_spin_cannot_hide_a_tiny_radial_torque():
    theta = np.deg2rad(30.0)
    h0, h2 = 6.0e4, 4.0e4
    current = current_for_cone(theta, h0, h2)
    phase = 2.0 * np.pi * np.arange(64) / 64
    omega = GAMMA0 * (h0 + h2 * np.cos(theta))
    cpp = cpp_torque()
    seed = np.concatenate((cone_seed(theta, phase), cone_seed(0.0, phase)), axis=1)

    def torque(m, j, alpha, gamma0, phase_rad):
        out = cpp(m, j, alpha, gamma0, phase_rad)
        # Its Euclidean norm is representable, its squared norm is not.
        out[..., 1, :] = (1e-190 * (j / current)) * m[..., 1, :]
        return out

    with pytest.raises(OrbitConvergenceError, match="maximum pointwise relative radial component"):
        solve_autonomous_current_orbit(
            axial_field(h0, h2),
            torque,
            seed_m=seed,
            reference_m=[[0.0, 0.0, 1.0], [0.0, 0.0, 1.0]],
            gamma0_m_per_a_s=GAMMA0,
            alpha=[ALPHA, ALPHA],
            current_density_a_per_m2=current,
            frequency_seed_rad_s=omega,
            saturation_magnetization_a_per_m=MS,
            spin_volumes_m3=[VOLUME, VOLUME],
            harmonics=1,
        )


def test_certificate_rejects_radial_component_at_tiny_spin_volume_weight():
    theta = np.deg2rad(30.0)
    h0, h2 = 6.0e4, 4.0e4
    current = current_for_cone(theta, h0, h2)
    phase = 2.0 * np.pi * np.arange(64) / 64
    omega_seed = GAMMA0 * (h0 + h2 * np.cos(theta))
    cpp = cpp_torque()

    def radial_torque(m, j, alpha, gamma0, phase_rad):
        result = cpp(m, j, alpha, gamma0, phase_rad)
        result[..., 1, :] += omega_seed * m[..., 1, 0, None] * m[..., 1, :]
        return result

    with pytest.raises(OrbitConvergenceError, match="maximum pointwise relative radial component"):
        solve_autonomous_current_orbit(
            axial_field(h0, h2),
            radial_torque,
            seed_m=np.repeat(cone_seed(theta, phase), 2, axis=1),
            reference_m=[[0.0, 0.0, 1.0], [0.0, 0.0, 1.0]],
            gamma0_m_per_a_s=GAMMA0,
            alpha=[ALPHA, ALPHA],
            current_density_a_per_m2=current,
            frequency_seed_rad_s=omega_seed,
            saturation_magnetization_a_per_m=MS,
            spin_volumes_m3=[VOLUME, VOLUME * 1e-24],
            harmonics=1,
        )


@pytest.mark.parametrize(
    ("azimuthal", "message"),
    [(True, "full off-grid LLGS residual"), (False, "full-orbit power imbalance")],
)
def test_off_grid_certificate_separates_local_motion_and_conservative_power(azimuthal, message):
    theta = np.deg2rad(30.0)
    h0, h2 = 6.0e4, 4.0e4
    current = current_for_cone(theta, h0, h2)
    phase = 2.0 * np.pi * np.arange(64) / 64
    omega = GAMMA0 * (h0 + h2 * np.cos(theta))
    cpp = cpp_torque()

    def aliased_torque(m, j, alpha, gamma0, phase_rad):
        out = cpp(m, j, alpha, gamma0, phase_rad)
        # Both autonomous terms vanish at the projection nodes of the seed.
        # Only the polar term does work in the static axial field.
        phi = np.arctan2(m[..., 1], m[..., 0])[..., None]
        azimuth = np.cross([0.0, 0.0, 1.0], m)
        if azimuthal:
            delta = 0.1 * (j / current) * omega * np.sin(64 * phi) * azimuth
            out[..., 1, :] += delta[..., 1, :]
        else:
            polar = np.cross(azimuth, m)
            out += 1e-9 * (j / current) * omega * (1.0 - np.cos(64 * phi)) * polar
        return out

    with pytest.raises(OrbitConvergenceError, match=message):
        solve_autonomous_current_orbit(
            axial_field(h0, h2), aliased_torque,
            seed_m=np.repeat(cone_seed(theta, phase), 2, axis=1),
            reference_m=[[0.0, 0.0, 1.0], [0.0, 0.0, 1.0]],
            gamma0_m_per_a_s=GAMMA0,
            alpha=[ALPHA, ALPHA],
            current_density_a_per_m2=current,
            frequency_seed_rad_s=omega,
            saturation_magnetization_a_per_m=MS,
            spin_volumes_m3=[VOLUME, VOLUME * 1e-24],
            harmonics=1, phase_samples=64, validation_samples=129,
            residual_rtol=1e-8, power_balance_rtol=1e-10,
        )


@pytest.mark.parametrize("current", [-5.0e9, 5.0e9])
@pytest.mark.parametrize("source", ["cpp", "sot"])
def test_signed_torques_match_implicit_gilbert_solve(current, source):
    m = np.array([[0.6, 0.0, 0.8], [0.0, -0.8, 0.6]])
    axis = np.array([2.0, -1.0, 2.0]) / 3.0
    ms = np.array([MS, 0.6 * MS])
    alpha = np.array([0.07, 0.03])
    weights = np.array([0.75, 0.4])
    if source == "cpp":
        torque = SlonczewskiCPP(
            ms, THICKNESS, axis, POLARIZATION, LAMBDA,
            epsilon_prime=-0.08, degree=0.65, drive_weights=weights,
        )
    else:
        torque = SpinHallSOT(
            ms, THICKNESS, axis, damping_like_efficiency=0.21,
            field_like_efficiency=-0.08, drive_weights=weights,
        )

    actual = torque(m, current, alpha, GAMMA0, np.array([0.0]))
    for i, spin in enumerate(m):
        # Build the unconverted torques, then invert I - alpha [m]x.
        skew = np.cross(spin, np.eye(3)).T
        dl = (spin @ axis) * spin - axis
        fl = skew @ axis
        rate = GAMMA0 * HBAR * current * weights[i] / (ELEMENTARY_CHARGE * MU0 * ms[i] * THICKNESS)
        if source == "cpp":
            g = 0.65 * POLARIZATION * LAMBDA**2 / (
                LAMBDA**2 + 1.0 + (LAMBDA**2 - 1.0) * (spin @ axis)
            )
            raw = rate * (g * dl - 0.08 * fl)
        else:
            raw = 0.5 * rate * (-0.21 * dl - 0.08 * fl)
        expected = np.linalg.solve(np.eye(3) - alpha[i] * skew, raw)
        np.testing.assert_allclose(actual[i], expected, rtol=2e-14, atol=0.0)


def test_cpp_drive_weights_are_elementwise_and_per_spin_alpha_is_accepted():
    torque = cpp_torque(drive_weights=[1.0, 0.0])
    m = np.array([[[1.0, 0.0, 0.0], [1.0, 0.0, 0.0]]])
    alpha = np.array([0.01, 0.03])
    result = torque(m, -5.0e9, alpha, GAMMA0, np.array([0.0]))
    assert result.shape == m.shape
    assert np.linalg.norm(result[0, 0]) > 0.0
    np.testing.assert_array_equal(result[0, 1], np.zeros(3))


def test_fixed_current_solver_rejects_zero_current_and_nonpositive_damping():
    phase = 2.0 * np.pi * np.arange(64) / 64
    with pytest.raises(ValueError, match="nonzero"):
        solve_anchor(np.deg2rad(30.0), 0.0)
    with pytest.raises(ValueError, match="positive"):
        solve_autonomous_current_orbit(
            axial_field(6.0e4, 4.0e4),
            cpp_torque(),
            seed_m=cone_seed(np.deg2rad(30.0), phase),
            reference_m=[[0.0, 0.0, 1.0]],
            gamma0_m_per_a_s=GAMMA0,
            alpha=0.0,
            current_density_a_per_m2=-7.8e9,
            frequency_seed_rad_s=2.1e10,
            saturation_magnetization_a_per_m=MS,
            spin_volumes_m3=VOLUME,
            harmonics=1,
        )


def test_safeguarded_newton_damps_a_full_step_outside_the_lambert_chart():
    reference = np.array([[0.0, 0.0, 1.0]])
    frame = _make_tangent_frame(reference)
    rejected_chart_trials = []

    def residual(state):
        q = np.array([[[state[0], 0.0]]])
        try:
            _chart_differential(q, reference, frame)
        except OrbitConvergenceError:
            rejected_chart_trials.append(float(state[0]))
            raise
        offset = state[0] - 1.0
        return np.array([offset + 0.49 * offset**2])

    solution = _safeguarded_newton(
        residual, [0.0], tolerance=1e-11, max_evaluations=100,
    )

    assert solution[0] == pytest.approx(1.0, abs=1e-10)
    assert rejected_chart_trials
    assert all(abs(value) >= 2.0 for value in rejected_chart_trials)


def test_shape_anisotropy_shno_matches_signed_spin_hall_current_and_cone():
    theta = np.deg2rad(40.0)
    h0, h2 = 6.0e4, -4.0e4
    hz = h0 + h2 * np.cos(theta)
    xi_dl, xi_fl = 0.18, 0.07
    omega_dl = -ALPHA * GAMMA0 * hz / (1.0 - ALPHA * xi_fl / xi_dl)
    current = omega_dl * 2.0 * ELEMENTARY_CHARGE * MU0 * MS * THICKNESS / (
        GAMMA0 * HBAR * xi_dl
    )
    omega = GAMMA0 * hz - omega_dl * xi_fl / xi_dl
    torque = SpinHallSOT(
        saturation_magnetization_a_per_m=MS,
        free_layer_thickness_m=THICKNESS,
        spin_polarization=(0.0, 0.0, 1.0),
        damping_like_efficiency=xi_dl,
        field_like_efficiency=xi_fl,
    )
    phase = 2.0 * np.pi * np.arange(64) / 64
    orbit = solve_autonomous_current_orbit(
        axial_field(h0, h2),
        torque,
        seed_m=cone_seed(theta, phase),
        reference_m=[[0.0, 0.0, 1.0]],
        gamma0_m_per_a_s=GAMMA0,
        alpha=ALPHA,
        current_density_a_per_m2=current,
        frequency_seed_rad_s=0.98 * omega,
        saturation_magnetization_a_per_m=MS,
        spin_volumes_m3=VOLUME,
        harmonics=1,
    )

    assert current < 0.0
    assert orbit.current_density_a_per_m2 == current
    assert orbit.angular_frequency_rad_s == pytest.approx(omega, rel=2e-9)
    np.testing.assert_allclose(orbit.magnetization(phase), cone_seed(theta, phase), atol=1e-8)
    assert orbit.relative_llgs_residual < 1e-9
    assert orbit.gilbert_work_power_w < 0.0 < orbit.current_work_power_w
    assert orbit.relative_power_imbalance < 1e-8


def test_autonomous_p1_orbit_closes_under_independent_time_integration():
    example = (
        Path(__file__).resolve().parents[3]
        / "examples"
        / "validation"
        / "fem_autonomous_2c_p1_cpu_reference.py"
    )
    check = runpy.run_path(str(example))["check_fem_p1_autonomous_orbit"]
    check()
