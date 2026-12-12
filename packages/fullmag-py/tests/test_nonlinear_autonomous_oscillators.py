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


def current_for_cone(theta, h0, h2, h4=0.0):
    mz = np.cos(theta)
    hz = h0 + h2 * mz + h4 * mz**2
    g = POLARIZATION * LAMBDA**2 / (
        LAMBDA**2 + 1.0 - (LAMBDA**2 - 1.0) * mz
    )
    return -ALPHA * ELEMENTARY_CHARGE * MU0 * MS * THICKNESS * hz / (HBAR * g)


def solve_anchor(theta, current, *, h0=6.0e4, h2=4.0e4, h4=0.0):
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
    )


def test_cpp_stno_oracle_has_expected_signed_current_frequency_and_power():
    theta = np.deg2rad(30.0)
    h0, h2 = 6.0e4, 4.0e4
    current = current_for_cone(theta, h0, h2)
    orbit = solve_anchor(theta, current, h0=h0, h2=h2)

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


def test_palc_crosses_current_fold_in_separate_axisymmetric_fixture():
    h0, h2, h4 = 6.0e4, 4.0e4, 1.0e4
    theta0, theta1 = np.deg2rad([60.0, 80.0])
    current0 = current_for_cone(theta0, h0, h2, h4)
    current1 = current_for_cone(theta1, h0, h2, h4)
    phase = 2.0 * np.pi * np.arange(64) / 64
    branch = continue_autonomous_current_branch(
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
        continuation_steps=5,
        arclength_step=0.08,
    )

    signed_currents = np.array([point.current_density_a_per_m2 for point in branch.points])
    increments = np.diff(signed_currents)
    assert np.any(increments < 0.0)
    assert np.any(increments > 0.0)
    assert all(point.relative_llgs_residual < 1e-8 for point in branch.points)
    assert all(point.relative_power_imbalance < 1e-6 for point in branch.points)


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
