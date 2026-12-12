from __future__ import annotations

import numpy as np
import pytest

from fullmag.analysis.dispersive_self_energies import EddyCurrentSelfEnergy, RadiationPortSelfEnergy


def test_eddy_resolvent_matches_direct_maxwell_solve_and_joule_power():
    stiffness = np.array([[4.0, 0.6j], [-0.6j, 2.0]])
    conductivity = np.array([[0.7, 0.1], [0.1, 0.5]])
    coupling = np.array([[0.9, 0.4j], [0.3 + 0.1j, 0.2]])
    eddy = EddyCurrentSelfEnergy(stiffness, conductivity, coupling)

    for omega in (0.0, 2.1, 2.1 + 0.14j):
        expected = coupling.conj().T @ (
            np.linalg.solve(stiffness, coupling)
            - np.linalg.solve(stiffness + 1j * omega * conductivity, coupling)
        )
        np.testing.assert_allclose(eddy.evaluate(omega), expected, atol=1e-14)
    omega = 2.1
    magnetization = np.array([0.6, 0.2 - 0.3j])
    potential = np.linalg.solve(stiffness + 1j * omega * conductivity, coupling @ magnetization)
    work = magnetization.conj() @ eddy.evaluate(omega) @ magnetization
    assert work.imag == pytest.approx((omega * (potential.conj() @ conductivity @ potential)).real)
    assert work.real > 0


def test_eddy_static_limit_keeps_the_small_dissipative_term():
    eddy = EddyCurrentSelfEnergy([[4]], [[2]], [[3]])
    assert np.array_equal(eddy.evaluate(0), [[0]])
    assert eddy.evaluate(1e-20)[0, 0].imag == pytest.approx(9 / 8 * 1e-20, rel=1e-13, abs=0)
    assert np.array_equal(EddyCurrentSelfEnergy([[4]], [[0]], [[3]]).evaluate(3j), [[0]])
    with pytest.raises(ValueError, match="diffusion pole"):
        eddy.evaluate(2j)


@pytest.mark.parametrize(
    ("stiffness", "conductivity", "message"),
    [
        ([[0]], [[1]], "positive definite"),
        ([[1]], [[-1]], "positive semidefinite"),
        ([[2, 1j], [1j, 2]], [[1, 0], [0, 1]], "Hermitian"),
    ],
)
def test_eddy_requires_gauge_fixed_passive_blocks(stiffness, conductivity, message):
    with pytest.raises(ValueError, match=message):
        EddyCurrentSelfEnergy(stiffness, conductivity, np.ones((len(stiffness), 1)))


def test_port_outgoing_and_evanescent_signs_and_cutoff_rejection():
    propagating = RadiationPortSelfEnergy(
        weight_j_m=[[2.0]], cutoff_rad_s=3.0, wave_speed_m_s=2.0, reference_rad_s=5.0,
    )
    evanescent = RadiationPortSelfEnergy(
        weight_j_m=[[2.0]], cutoff_rad_s=3.0, wave_speed_m_s=2.0, reference_rad_s=1.0,
    )
    assert propagating.propagation_constant(5.0) == pytest.approx(2.0)
    assert propagating.evaluate(5.0)[0, 0] == pytest.approx(4j)
    assert evanescent.propagation_constant(0.0) == pytest.approx(-1.5j)
    assert evanescent.evaluate(0.0)[0, 0] == pytest.approx(3.0)
    for port in (propagating, evanescent):
        with pytest.raises(ValueError, match="cutoff"):
            port.evaluate(3 + 0.1j)


@pytest.mark.parametrize(("real_part", "cutoff"), [(2.5, 1.0), (0.5, 1.0)])
def test_port_frequency_dependence_is_holomorphic_on_the_selected_sheet(real_part, cutoff):
    port = RadiationPortSelfEnergy(
        weight_j_m=np.eye(2), cutoff_rad_s=cutoff, wave_speed_m_s=2,
        reference_rad_s=real_part,
    )
    frequency = real_part + 0.16j
    q = port.propagation_constant(frequency)
    assert q * q == pytest.approx((frequency**2 - cutoff**2) / 4)
    epsilon = 1e-5
    dy = (port.propagation_constant(frequency + 1j * epsilon)
          - port.propagation_constant(frequency - 1j * epsilon)) / (2j * epsilon)
    assert dy == pytest.approx(frequency / (4 * q), rel=5e-10)


def test_zero_cutoff_port_has_exact_passive_magnon_pole():
    omega0, speed, weight = 3.4, 2.1, 0.6
    port = RadiationPortSelfEnergy(
        weight_j_m=[[weight]], cutoff_rad_s=0.0, wave_speed_m_s=speed, reference_rad_s=omega0,
    )
    root = omega0 / (1.0 - 1j * weight / speed)
    assert root.imag > 0.0
    assert omega0 - root + port.evaluate(root)[0, 0] == pytest.approx(0.0, abs=1e-14)


def test_active_port_weight_is_rejected():
    with pytest.raises(ValueError, match="positive semidefinite"):
        RadiationPortSelfEnergy(
            weight_j_m=[[1, 2], [2, 1]], cutoff_rad_s=0, wave_speed_m_s=2, reference_rad_s=1,
        )


def test_contour_solver_combines_radiation_and_eddy_current_self_energies():
    from fullmag.analysis.hbar_nep import ComplexRectangle, solve_beyn_contour

    omega0, tau, coupling, port_rate = 3.4, 0.1, 0.45, 0.2
    eddy = EddyCurrentSelfEnergy([[4]], [[4 * tau]], [[2 * np.sqrt(coupling)]])
    port = RadiationPortSelfEnergy(
        weight_j_m=[[port_rate]], cutoff_rad_s=0, wave_speed_m_s=1, reference_rad_s=omega0,
    )

    def pencil(omega):
        return np.array([[omega0 - omega]]) + eddy.evaluate(omega) + port.evaluate(omega)

    # Clear the diffusion denominator and independently solve the quadratic.
    linear_port = -1 + 1j * port_rate
    expected = min(np.roots([
        linear_port * 1j * tau, linear_port + 1j * tau * (omega0 + coupling), omega0,
    ]), key=lambda root: abs(root - omega0))
    assert expected.imag > 0
    rectangle = ComplexRectangle(
        expected.real - 0.5, expected.real + 0.5, expected.imag - 0.5, expected.imag + 0.5,
    )
    result = solve_beyn_contour(pencil, rectangle, quadrature_points=128)
    [root] = result.roots
    assert root.value == pytest.approx(expected, rel=1e-10)
    assert root.scaled_residual < 1e-9


def test_port_contour_newton_stays_on_analytic_side_of_cutoff():
    from fullmag.analysis.hbar_nep import ComplexRectangle, solve_beyn_contour

    cutoff = 1.0e9
    detuned_frequency = cutoff + 1.0
    speed = 1.0
    normalized_coupling = 0.1
    weight = normalized_coupling * speed / np.sqrt(2.0 * cutoff)
    port = RadiationPortSelfEnergy(
        weight_j_m=[[weight]],
        cutoff_rad_s=cutoff,
        wave_speed_m_s=speed,
        reference_rad_s=detuned_frequency,
    )

    def pencil(omega):
        return np.asarray([[detuned_frequency - omega]]) + port.evaluate(omega)

    contour = ComplexRectangle(cutoff + 0.5, cutoff + 1.5, -0.5, 0.5)
    result = solve_beyn_contour(
        pencil, contour, quadrature_points=64, residual_tolerance=1.0e-16,
    )
    assert len(result.roots) == 1, result
    root = result.roots[0]
    beta = weight / speed
    expected_offsets = np.roots([
        1.0 + beta**2,
        -2.0 + 2.0 * beta**2 * cutoff,
        1.0,
    ])
    expected_offset = next(offset for offset in expected_offsets if offset.imag > 0.0)
    assert root.value.imag > 0.0
    assert root.value.real == pytest.approx(cutoff + expected_offset.real, abs=1.0e-5)
    assert root.value.imag == pytest.approx(expected_offset.imag, abs=1.0e-6)
    assert abs(pencil(root.value)[0, 0]) < 1.0e-6
