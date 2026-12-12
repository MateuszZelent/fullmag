"""Tests for the isolated-mode Kerr--Bloch CPU reference."""

import numpy as np
import pytest
from scipy.linalg import eig

from fullmag.analysis.kerr_bloch import (
    MU0,
    KerrBlochError,
    KerrBlochResonanceError,
    QuadraticMicromagneticModel,
    compute_kerr_bloch,
)


def _exchange_model(*, k_field=9.0e5, exchange=1.6e-12, demag=None):
    return QuadraticMicromagneticModel(
        saturation_magnetization_a_per_m=4.0e5,
        volume_m3=1.0e-24,
        gamma0_m_per_a_s=2.21e5,
        bias_field_a_per_m=[0.0, 0.0, k_field],
        exchange_stiffness_j_per_m=exchange,
        demag_tensor=demag,
    )


@pytest.mark.parametrize("signed_k", [-1.2e8, 0.0, 1.2e8])
def test_exchange_matches_exact_circular_cone_law(signed_k):
    model = _exchange_model()
    result = compute_kerr_bloch(
        model, equilibrium_m=[0.0, 0.0, 1.0], k_rad_per_m=signed_k,
    )
    ms = model.saturation_magnetization_a_per_m
    gamma = model.gamma0_m_per_a_s
    exchange = model.exchange_stiffness_j_per_m
    field = model.bias_field_a_per_m[2]
    expected_frequency = gamma * (
        field + 2.0 * exchange * signed_k**2 / (MU0 * ms)
    )
    expected_kerr = -4.0 * gamma * exchange * signed_k**2 / (MU0 * ms)

    assert result.angular_frequency_rad_s == pytest.approx(expected_frequency, rel=3e-14)
    assert result.kerr_coefficient_rad_s == pytest.approx(expected_kerr, rel=3e-14, abs=1e-10)
    assert result.direct_kerr_rad_s == pytest.approx(expected_kerr, rel=3e-14, abs=1e-10)
    assert result.dc_kerr_rad_s == pytest.approx(0.0, abs=1e-10)
    assert result.second_harmonic_kerr_rad_s == pytest.approx(0.0, abs=1e-10)
    assert result.maximum_cone_factor == pytest.approx(1.0, abs=2e-14)
    assert result.action_for_cone(np.pi / 2.0) == pytest.approx(0.5, abs=2e-14)
    assert result.frequency_at_action(0.1) == pytest.approx(
        expected_frequency + 0.1 * expected_kerr, rel=3e-14,
    )
    metric = 1j * model.spin_action_j_s * np.array([[0.0, 1.0], [-1.0, 0.0]])
    action_ratio = np.vdot(result.mode, metric @ result.mode) / result.action_normalization_j_s
    assert action_ratio.real == pytest.approx(1.0, rel=3e-14, abs=0.0)
    assert action_ratio.imag == pytest.approx(0.0, abs=3e-14)
    assert result.equilibrium_relative_residual < 1e-14
    assert result.dc_relative_residual < 1e-14
    assert result.second_harmonic_relative_residual < 1e-14


def test_perpendicular_demag_shift_is_the_static_dc_channel():
    model = _exchange_model(
        k_field=2.0e6,
        exchange=0.0,
        demag=np.diag([0.0, 0.0, 1.0]),
    )
    result = compute_kerr_bloch(
        model, equilibrium_m=[0.0, 0.0, 1.0], k_rad_per_m=0.0,
    )
    expected = 2.0 * model.gamma0_m_per_a_s * model.saturation_magnetization_a_per_m
    assert result.kerr_coefficient_rad_s == pytest.approx(expected, rel=3e-14)
    assert result.dc_kerr_rad_s == pytest.approx(expected, rel=3e-14)
    assert result.direct_kerr_rad_s == pytest.approx(0.0, abs=1e-10)
    assert result.second_harmonic_kerr_rad_s == pytest.approx(0.0, abs=1e-10)


def test_oblique_uniaxial_state_exercises_both_dressing_channels():
    ms, volume, gamma = 4.0e5, 1.0e-24, 2.21e5
    angle, ku, hz, exchange = 0.52, 2.0e5, 9.0e5, 1.2e-11
    hx = -2.0 * ku * np.sin(angle) * np.cos(angle) / (MU0 * ms)
    model = QuadraticMicromagneticModel(
        saturation_magnetization_a_per_m=ms,
        volume_m3=volume,
        gamma0_m_per_a_s=gamma,
        bias_field_a_per_m=[hx, 0.0, hz],
        exchange_stiffness_j_per_m=exchange,
        uniaxial_anisotropy_j_per_m3=ku,
        easy_axis=[np.sin(angle), 0.0, np.cos(angle)],
    )
    result = compute_kerr_bloch(
        model, equilibrium_m=[0.0, 0.0, 1.0], k_rad_per_m=3.0e7,
    )

    assert abs(result.dc_kerr_rad_s) > 1e9
    assert abs(result.second_harmonic_kerr_rad_s) > 1e9
    assert np.linalg.norm(result.dc_forcing_j) > 0.0
    assert np.linalg.norm(result.second_harmonic_forcing_j) > 0.0
    assert result.dc_relative_residual < 1e-12
    assert result.second_harmonic_relative_residual < 1e-12
    assert result.two_k_detuning_ratio > 1e-10
    assert result.kerr_coefficient_rad_s == pytest.approx(
        result.direct_kerr_rad_s + result.dc_kerr_rad_s
        + result.second_harmonic_kerr_rad_s,
        rel=2e-15,
    )


def test_signed_demag_is_applied_in_k_and_two_k_sectors():
    ms, volume, gamma, exchange = 4.0e5, 1.0e-24, 2.21e5, 1.6e-12
    evaluated = []

    def demag(signed_k):
        evaluated.append(float(signed_k))
        odd = 0.015 * np.tanh(signed_k * 1.0e-8)
        return np.array([
            [0.16, 1j * odd, 0.0],
            [-1j * odd, 0.16, 0.0],
            [0.0, 0.0, 0.68],
        ])

    model = QuadraticMicromagneticModel(
        saturation_magnetization_a_per_m=ms,
        volume_m3=volume,
        gamma0_m_per_a_s=gamma,
        bias_field_a_per_m=[0.0, 0.0, 9.0e5],
        exchange_stiffness_j_per_m=exchange,
        demag_tensor=demag,
    )
    positive = compute_kerr_bloch(
        model, equilibrium_m=[0.0, 0.0, 1.0], k_rad_per_m=1.2e8,
    )
    negative = compute_kerr_bloch(
        model, equilibrium_m=[0.0, 0.0, 1.0], k_rad_per_m=-1.2e8,
    )
    assert 1.2e8 in evaluated and -1.2e8 in evaluated
    assert 2.4e8 in evaluated and -2.4e8 in evaluated
    assert positive.angular_frequency_rad_s != pytest.approx(
        negative.angular_frequency_rad_s, rel=1e-10,
    )
    assert positive.kerr_coefficient_rad_s != pytest.approx(
        negative.kerr_coefficient_rad_s, rel=1e-10,
    )


def test_rejects_nonstationary_state_and_invalid_signed_demag():
    ms, volume, gamma = 4.0e5, 1.0e-24, 2.21e5
    angle, ku = 0.4, 2.0e5
    model = QuadraticMicromagneticModel(
        ms, volume, gamma, [0.0, 0.0, 9.0e5],
        uniaxial_anisotropy_j_per_m3=ku,
        easy_axis=[np.sin(angle), 0.0, np.cos(angle)],
    )
    with pytest.raises(KerrBlochError, match="not stationary"):
        compute_kerr_bloch(model, equilibrium_m=[0.0, 0.0, 1.0], k_rad_per_m=0.0)

    def invalid_demag(signed_k):
        return np.array([
            [0.2, 1j * (0.03 if signed_k >= 0.0 else 0.01), 0.0],
            [-1j * (0.03 if signed_k >= 0.0 else 0.01), 0.2, 0.0],
            [0.0, 0.0, 0.6],
        ])

    with pytest.raises(ValueError, match=r"N\(-k\)"):
        _exchange_model(demag=invalid_demag).quadratic_hessian(1.0e8)


def test_rejects_dc_saddle_even_when_requested_k_mode_is_stable():
    ms, volume, gamma = 4.0e5, 1.0e-24, 2.21e5
    model = QuadraticMicromagneticModel(
        ms, volume, gamma, [0.0, 0.0, 1.0e5],
        exchange_stiffness_j_per_m=1.6e-11,
        uniaxial_anisotropy_j_per_m3=1.0e5,
        easy_axis=[1.0, 0.0, 0.0],
    )
    equilibrium = np.array([0.0, 0.0, 1.0])
    frame = np.array([[1.0, 0.0], [0.0, 1.0], [0.0, 0.0]])
    zeeman_gradient = MU0 * ms * volume * np.array([0.0, 0.0, 1.0e5])
    gradient = model.quadratic_hessian(0.0) @ equilibrium - zeeman_gradient
    curvature = float(np.real(np.vdot(equilibrium, gradient)))
    hessians = [
        frame.T @ model.quadratic_hessian(sector) @ frame - curvature * np.eye(2)
        for sector in (0.0, 1.0e8, 2.0e8)
    ]
    dc_eigenvalues = np.linalg.eigvalsh(hessians[0])
    assert dc_eigenvalues[0] < 0.0 < dc_eigenvalues[1]
    assert np.all(np.linalg.eigvalsh(hessians[1]) > 0.0)
    assert np.all(np.linalg.eigvalsh(hessians[2]) > 0.0)
    growth_rate = np.sqrt(-np.linalg.det(hessians[0])) / model.spin_action_j_s
    assert growth_rate == pytest.approx(3.814330405e10, rel=1e-10)
    with pytest.raises(KerrBlochError, match="not a strict local minimum"):
        compute_kerr_bloch(model, equilibrium_m=equilibrium, k_rad_per_m=1.0e8)


def test_rejects_nonminimum_k_sector_with_chiral_positive_frequencies():
    ms, volume, gamma = 4.0e5, 1.0e-24, 2.21e5

    def demag(signed_k):
        odd = 0.1 * np.tanh(signed_k * 1.0e-8)
        return np.array([
            [1.0, 1j * odd, 0.0],
            [-1j * odd, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ])

    model = QuadraticMicromagneticModel(
        ms, volume, gamma, [0.0, 0.0, 1.0e3], demag_tensor=demag,
    )
    equilibrium = np.array([0.0, 0.0, 1.0])
    frame = np.array([[1.0, 0.0], [0.0, 1.0], [0.0, 0.0]])
    zeeman_gradient = MU0 * ms * volume * np.array([0.0, 0.0, 1.0e3])
    gradient = model.quadratic_hessian(0.0) @ equilibrium - zeeman_gradient
    curvature = float(np.real(np.vdot(equilibrium, gradient)))
    h0 = frame.T @ model.quadratic_hessian(0.0) @ frame - curvature * np.eye(2)
    h_k = frame.T @ model.quadratic_hessian(1.0e8) @ frame - curvature * np.eye(2)
    assert np.all(np.linalg.eigvalsh(h0) > 0.0)
    assert np.linalg.eigvalsh(h_k)[0] < 0.0

    gyrotropic = model.spin_action_j_s * np.array([[0.0, 1.0], [-1.0, 0.0]])
    eigenvalues, eigenvectors = eig(h_k, 1j * gyrotropic)
    assert np.all(eigenvalues.real > 0.0)
    assert np.all(np.abs(eigenvalues.imag) < 1e-8 * eigenvalues.real)
    signatures = [
        float(np.real(np.vdot(vector, (1j * gyrotropic) @ vector)))
        for vector in eigenvectors.T
    ]
    assert signatures[0] * signatures[1] < 0.0
    with pytest.raises(KerrBlochError, match="k tangent Hessian is not positive definite"):
        compute_kerr_bloch(model, equilibrium_m=equilibrium, k_rad_per_m=1.0e8)


def test_rejects_unstable_second_harmonic_hessian():
    ms, volume, gamma = 4.0e5, 1.0e-24, 2.21e5
    model = QuadraticMicromagneticModel(
        ms, volume, gamma, [0.0, 0.0, 3.5e5],
        demag_tensor=lambda signed_k: np.diag([
            np.exp(-(abs(signed_k) / 1.0e8) ** 4), 1.0, 1.0,
        ]),
    )
    equilibrium = np.array([0.0, 0.0, 1.0])
    frame = np.array([[1.0, 0.0], [0.0, 1.0], [0.0, 0.0]])
    zeeman_gradient = MU0 * ms * volume * np.array([0.0, 0.0, 3.5e5])
    gradient = model.quadratic_hessian(0.0) @ equilibrium - zeeman_gradient
    curvature = float(np.real(np.vdot(equilibrium, gradient)))
    hessians = [
        frame.T @ model.quadratic_hessian(sector) @ frame - curvature * np.eye(2)
        for sector in (0.0, 1.0e8, 2.0e8)
    ]
    assert np.all(np.linalg.eigvalsh(hessians[0]) > 0.0)
    assert np.all(np.linalg.eigvalsh(hessians[1]) > 0.0)
    assert np.linalg.eigvalsh(hessians[2])[0] < 0.0
    with pytest.raises(KerrBlochError, match="2k tangent Hessian is not positive definite"):
        compute_kerr_bloch(model, equilibrium_m=equilibrium, k_rad_per_m=1.0e8)


def test_rejects_unresolved_zero_curvature_at_two_k():
    ms, volume, gamma = 4.0e5, 1.0e-24, 2.21e5

    def demag(signed_k):
        nxx = 1.0 if abs(signed_k) < 1.5e8 else 0.125
        return np.diag([nxx, 1.0, 1.0])

    model = QuadraticMicromagneticModel(
        ms, volume, gamma, [0.0, 0.0, 3.5e5], demag_tensor=demag,
    )
    equilibrium = np.array([0.0, 0.0, 1.0])
    frame = np.array([[1.0, 0.0], [0.0, 1.0], [0.0, 0.0]])
    zeeman_gradient = MU0 * ms * volume * np.array([0.0, 0.0, 3.5e5])
    gradient = model.quadratic_hessian(0.0) @ equilibrium - zeeman_gradient
    curvature = float(np.real(np.vdot(equilibrium, gradient)))
    hessians = [
        frame.T @ model.quadratic_hessian(sector) @ frame - curvature * np.eye(2)
        for sector in (0.0, 1.0e8, 2.0e8)
    ]
    assert np.all(np.linalg.eigvalsh(hessians[0]) > 0.0)
    assert np.all(np.linalg.eigvalsh(hessians[1]) > 0.0)
    assert abs(np.linalg.eigvalsh(hessians[2])[0]) <= (
        32 * np.finfo(float).eps * np.linalg.norm(hessians[2], ord=2)
    )
    with pytest.raises(KerrBlochError, match="2k tangent Hessian is not positive definite at FP64 resolution"):
        compute_kerr_bloch(model, equilibrium_m=equilibrium, k_rad_per_m=1.0e8)


def test_rejects_rank_loss_and_three_magnon_resonance():
    # With Ku1 < 0 and a balancing transverse field, the z equilibrium can be
    # made arbitrarily soft in one tangent direction while retaining omega > 0.
    angle, ku = np.pi / 4.0, -1.0e5
    ms, volume, gamma = 4.0e5, 1.0e-24, 2.21e5
    hz = 1.001 * abs(ku) / (MU0 * ms)
    hx = -2.0 * ku * np.sin(angle) * np.cos(angle) / (MU0 * ms)
    soft = QuadraticMicromagneticModel(
        ms, volume, gamma, [hx, 0.0, hz],
        uniaxial_anisotropy_j_per_m3=ku,
        easy_axis=[np.sin(angle), 0.0, np.cos(angle)],
    )
    with pytest.raises(KerrBlochError, match="rank deficient"):
        compute_kerr_bloch(
            soft, equilibrium_m=[0.0, 0.0, 1.0], k_rad_per_m=0.0,
            rank_rtol=2.0e-2,
        )

    # Pure exchange has omega(2k) = 2*omega(k) for this bias, an exact
    # second-harmonic resonance. The perturbative single-mode kernel rejects it.
    k = 1.0e8
    exchange = 1.6e-12
    field = 4.0 * exchange * k**2 / (MU0 * ms)
    resonant = _exchange_model(k_field=field, exchange=exchange)
    with pytest.raises(KerrBlochResonanceError, match="three-magnon resonance"):
        compute_kerr_bloch(
            resonant, equilibrium_m=[0.0, 0.0, 1.0], k_rad_per_m=k,
        )


@pytest.mark.parametrize("signed_k", [0.0, 3.0e7, -3.0e7])
def test_three_channel_kerr_predicts_slope_of_full_llg_orbit(signed_k):
    from fullmag.analysis.nonlinear_eigenmodes import solve_conservative_orbit

    ms, volume, gamma = 4e5, 1e-24, 2.21e5
    angle, ku, exchange = 0.52, 2e5, 1.2e-11
    axis = np.array([np.sin(angle), 0.0, np.cos(angle)])
    bias = np.array([-2 * ku * axis[0] * axis[2] / (MU0 * ms), 0.0, 9e5])
    model = QuadraticMicromagneticModel(
        saturation_magnetization_a_per_m=ms, volume_m3=volume, gamma0_m_per_a_s=gamma,
        bias_field_a_per_m=bias, exchange_stiffness_j_per_m=exchange,
        uniaxial_anisotropy_j_per_m3=ku, easy_axis=axis,
    )
    equilibrium = [[0.0, 0.0, 1.0]]
    prediction = compute_kerr_bloch(model, equilibrium_m=equilibrium[0], k_rad_per_m=signed_k)

    def effective_field(m, phase):
        harmonics = np.arange(len(phase) // 2 + 1)
        exchange_symbol = -(2 * exchange / (MU0 * ms)) * (harmonics * signed_k) ** 2
        exchange_field = np.fft.irfft(
            exchange_symbol[:, None, None] * np.fft.rfft(m, axis=0), n=len(phase), axis=0,
        )
        return bias + 2 * ku / (MU0 * ms) * (m @ axis)[..., None] * axis + exchange_field

    p = 2e-5
    phases = np.linspace(0, 2 * np.pi, 81, endpoint=False)
    q = 2 * np.sqrt(p) * np.real(np.exp(1j * phases[:, None]) * prediction.mode)
    norm_squared = np.sum(q**2, axis=-1)
    seed = np.column_stack((q * np.sqrt(1 - norm_squared[:, None] / 4), 1 - norm_squared / 2))
    orbit = solve_conservative_orbit(
        effective_field, seed[:, None, :], reference_m=equilibrium, gamma0_m_per_a_s=gamma,
        spin_action_j_s=MU0 * ms * volume / gamma,
        frequency_seed_rad_s=prediction.frequency_at_action(p),
        action_j_s=p * prediction.action_normalization_j_s, harmonics=5,
    )
    measured_slope = (orbit.angular_frequency_rad_s - prediction.angular_frequency_rad_s) / p
    assert orbit.relative_llg_residual < 1e-9
    assert measured_slope == pytest.approx(prediction.kerr_coefficient_rad_s, rel=1e-5)
