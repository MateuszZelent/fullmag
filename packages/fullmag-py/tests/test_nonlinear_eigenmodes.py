"""Independent finite-amplitude reference cases for conservative harmonic balance."""

import numpy as np
import pytest
from scipy.integrate import solve_ivp

from fullmag.analysis.nonlinear_eigenmodes import (
    OrbitConvergenceError,
    solve_conservative_orbit,
)


def cone(phase, angle):
    return np.stack(
        (np.sin(angle) * np.cos(phase), np.sin(angle) * np.sin(phase),
         np.full_like(phase, np.cos(angle))),
        axis=-1,
    )


def cubic_field(m, phase, strength=0.4):
    del phase
    return np.array([0.0, 0.0, 1.0]) - 2 * strength * m * (1 - m**2)


def solve(field, seed, *, harmonics, frequency=1.0, tolerance=1e-8, gamma=1.0, spins=1.0):
    return solve_conservative_orbit(
        field, seed, reference_m=np.tile([0.0, 0.0, 1.0], (seed.shape[1], 1)),
        gamma0_m_per_a_s=gamma, spin_action_j_s=spins,
        frequency_seed_rad_s=frequency, harmonics=harmonics, residual_rtol=tolerance,
    )


def test_larmor_mode_at_large_angle() -> None:
    phase = 2 * np.pi * np.arange(48) / 48
    seed = cone(phase, np.deg2rad(140))[:, None, :]
    result = solve(
        lambda m, _phase: np.broadcast_to([0.0, 0.0, 2000.0], m.shape),
        seed, harmonics=2, frequency=4.4e8, gamma=2.21e5, spins=3e-26,
    )
    assert result.angular_frequency_rad_s == pytest.approx(4.42e8, rel=1e-12)
    assert result.action_j_s == pytest.approx(3e-26 * (1 - np.cos(np.deg2rad(140))))
    np.testing.assert_allclose(result.magnetization(phase), seed, atol=1e-12)
    assert result.relative_llg_residual < 1e-10


def test_rejects_small_projected_residual_with_large_full_llg_residual() -> None:
    phase = 2 * np.pi * np.arange(48) / 48
    seed = cone(phase, np.pi / 3)[:, None, :]
    with pytest.raises(OrbitConvergenceError, match="unprojected LLG residual"):
        solve(cubic_field, seed, harmonics=2)


def test_cubic_orbit_closes_at_the_computed_period() -> None:
    phase = 2 * np.pi * np.arange(120) / 120
    seed = cone(phase, np.pi / 3)[:, None, :]
    for strength in np.linspace(0.08, 0.4, 5):
        result = solve(
            lambda m, t: cubic_field(m, t, strength),
            seed, harmonics=24, tolerance=2e-8,
        )
        seed = result.magnetization(phase)
    assert result.angular_frequency_rad_s == pytest.approx(0.872363195154102, rel=1e-8)
    initial = seed[0, 0]
    time = np.linspace(0, result.period_s, 100)
    integration = solve_ivp(
        lambda _, m: -np.cross(m, cubic_field(m, None)),
        (0, result.period_s), initial, t_eval=time, method="DOP853", rtol=1e-12, atol=1e-14,
    )
    assert integration.success
    np.testing.assert_allclose(
        integration.y.T, result.magnetization(time * result.angular_frequency_rad_s)[:, 0],
        rtol=0, atol=2e-8,
    )


def test_exchange_travelling_wave_on_periodic_grid() -> None:
    nsites = 12
    wave_number_step = 2 * np.pi / nsites
    angle = np.pi / 3
    phase = 2 * np.pi * np.arange(48) / 48
    seed = cone(phase[:, None] - np.arange(nsites) * wave_number_step, angle)

    def effective_field(m, _):
        return np.array([0, 0, 1]) + 2 * (
            np.roll(m, 1, axis=1) - 2 * m + np.roll(m, -1, axis=1)
        )

    frequency = 1 + 8 * np.sin(wave_number_step / 2)**2 * np.cos(angle)
    result = solve(effective_field, seed, harmonics=2, frequency=frequency)
    assert result.angular_frequency_rad_s == pytest.approx(frequency, rel=1e-11)
    np.testing.assert_allclose(result.magnetization(phase), seed, atol=1e-10)
    assert result.relative_llg_residual < 1e-10


def test_anharmonic_travelling_wave_closes_on_ring() -> None:
    nsites = 24
    kdx = 2 * np.pi / nsites
    phase = 2 * np.pi * np.arange(144) / 144
    seed = cone(phase, np.pi / 3)[:, None, :]
    frequency = 1 + 8 * np.sin(kdx / 2)**2 * np.cos(np.pi / 3)
    for strength in np.linspace(0.08, 0.4, 5):
        def shifted_field(m, phase):
            h = np.fft.rfftfreq(len(phase), 1 / len(phase))
            spectrum = np.fft.rfft(m, axis=0)
            exchange_symbol = -8 * np.sin(h * kdx / 2)**2
            exchange = np.fft.irfft(
                exchange_symbol[:, None, None] * spectrum, n=len(phase), axis=0,
            )
            return cubic_field(m, phase, strength) + exchange

        result = solve(
            shifted_field, seed, harmonics=38, frequency=frequency, tolerance=1e-8,
        )
        seed = result.magnetization(phase)
        frequency = result.angular_frequency_rad_s

    def rhs(_, state):
        m = state.reshape(nsites, 3)
        exchange = 2 * (np.roll(m, 1, axis=0) + np.roll(m, -1, axis=0) - 2 * m)
        return -np.cross(m, cubic_field(m, None) + exchange).ravel()

    initial = result.magnetization(-np.arange(nsites) * kdx)[:, 0]
    time = np.linspace(0, result.period_s, 100)
    integration = solve_ivp(
        rhs, (0, result.period_s), initial.ravel(),
        t_eval=time, method="DOP853", rtol=1e-12, atol=1e-14,
    )
    assert integration.success
    phase_over_ring = (time[:, None] * frequency - np.arange(nsites) * kdx).ravel()
    np.testing.assert_allclose(
        integration.y.T,
        result.magnetization(phase_over_ring).reshape(len(time), -1),
        rtol=0, atol=2e-8,
    )
    assert np.ptp(seed[:, 0, 2]) > 0.01


def _solve_uniform_modal_pair(modes, *, bias_by_spin=(1.0, 1.0)):
    phase = 2 * np.pi * np.arange(48) / 48
    angle = 1.15
    seed = np.repeat(cone(phase, angle)[:, None, :], 2, axis=1)
    weights = np.array([1.0, 2.0])
    frequency = np.dot(weights, bias_by_spin) / np.sum(weights) + 0.6 * np.cos(angle)

    def effective_field(m, _):
        return (np.asarray(bias_by_spin) + 0.6 * m[..., 2])[..., None] * [0, 0, 1]

    orbit = solve_conservative_orbit(
        effective_field, seed, reference_m=[[0, 0, 1], [0, 0, 1]], gamma0_m_per_a_s=1.0,
        spin_action_j_s=weights, frequency_seed_rad_s=0.93 * frequency, harmonics=2,
        tangent_modes=modes,
    )
    return orbit, frequency, np.sum(weights) * (1 - np.cos(angle))


def test_modal_rom_recovers_nonlinear_frequency_and_full_spin_action():
    modes = [
        [[2.0, 1.0, 0.0], [2.0, 1.0, 0.0]],
        [[0.0, -3.0, 0.0], [0.0, -3.0, 0.0]],
    ]
    orbit, frequency, action = _solve_uniform_modal_pair(modes)
    assert orbit.reduced_tangent_dimension == 2
    assert orbit.angular_frequency_rad_s == pytest.approx(frequency, rel=1e-12)
    assert orbit.action_j_s == pytest.approx(action, rel=1e-12)
    phase = np.linspace(0.0, 2 * np.pi, 137)
    expected = np.repeat(cone(phase, 1.15)[:, None, :], 2, axis=1)
    np.testing.assert_allclose(orbit.magnetization(phase), expected, atol=1e-10)
    assert orbit.relative_llg_residual < 1e-10


def test_modal_rom_preserves_full_seed_action_and_reports_projection_delta():
    phase = 2 * np.pi * np.arange(48) / 48
    seed = np.repeat(cone(phase, np.pi / 3)[:, None, :], 2, axis=1)
    weights = [1.0, 1.0]

    def effective_field(m, _phase):
        return np.broadcast_to([0.0, 0.0, 1.0], m.shape)

    common = dict(
        reference_m=[[0, 0, 1], [0, 0, 1]], gamma0_m_per_a_s=1.0,
        spin_action_j_s=weights, frequency_seed_rad_s=1.0, harmonics=2,
    )
    full = solve_conservative_orbit(effective_field, seed, **common)
    first_spin_modes = np.zeros((2, 2, 3))
    first_spin_modes[0, 0, 0] = 1.0
    first_spin_modes[1, 0, 1] = 1.0
    rom = solve_conservative_orbit(
        effective_field, seed, tangent_modes=first_spin_modes, **common,
    )

    assert full.action_j_s == pytest.approx(1.0, rel=1e-12)
    assert rom.action_j_s == pytest.approx(full.action_j_s, rel=1e-12)
    assert rom.seed_action_projection_delta_j_s == pytest.approx(0.5, rel=1e-12)
    assert rom.relative_llg_residual < 1e-10


def test_modal_rom_reports_when_projection_removes_all_seed_motion():
    phase = 2 * np.pi * np.arange(48) / 48
    seed = np.repeat(cone(phase, np.pi / 3)[:, None, :], 2, axis=1)
    seed[:, 0, :] = [0.0, 0.0, 1.0]

    def effective_field(m, _phase):
        return np.broadcast_to([0.0, 0.0, 1.0], m.shape)

    first_spin_modes = np.zeros((2, 2, 3))
    first_spin_modes[0, 0, 0] = 1.0
    first_spin_modes[1, 0, 1] = 1.0
    with pytest.raises(OrbitConvergenceError, match="modal ROM removed all seed motion.*target action"):
        solve_conservative_orbit(
            effective_field, seed, reference_m=[[0, 0, 1], [0, 0, 1]],
            gamma0_m_per_a_s=1.0, spin_action_j_s=[1.0, 1.0],
            frequency_seed_rad_s=1.0, harmonics=2, tangent_modes=first_spin_modes,
        )


def test_modal_rom_fails_clearly_when_target_action_exceeds_its_chart():
    phase = 2 * np.pi * np.arange(48) / 48
    seed = np.repeat(cone(phase, np.pi / 3)[:, None, :], 2, axis=1)

    def effective_field(m, _phase):
        return np.broadcast_to([0.0, 0.0, 1.0], m.shape)

    first_spin_modes = np.zeros((2, 2, 3))
    first_spin_modes[0, 0, 0] = 1.0
    first_spin_modes[1, 0, 1] = 1.0
    with pytest.raises(OrbitConvergenceError, match="modal ROM left the Lambert chart.*target action"):
        solve_conservative_orbit(
            effective_field, seed, reference_m=[[0, 0, 1], [0, 0, 1]],
            gamma0_m_per_a_s=1.0, spin_action_j_s=[0.1, 0.9],
            frequency_seed_rad_s=1.0, harmonics=2, tangent_modes=first_spin_modes,
        )


def test_modal_rom_rejects_an_orbit_that_leaks_into_discarded_modes():
    modes = [[[1.0, 0.0, 0.0]] * 2, [[0.0, 1.0, 0.0]] * 2]
    with pytest.raises(OrbitConvergenceError, match="unprojected LLG residual"):
        _solve_uniform_modal_pair(modes, bias_by_spin=(1.0, 2.0))


@pytest.mark.parametrize(
    ("modes", "message"),
    [
        ([[[1, 0, 0], [0, 0, 0]], [[0, 0, 0], [1, 0, 0]]], "symplectic"),
        ([[[1, 0, 0], [1, 0, 0]], [[2, 0, 0], [2, 0, 0]]], "independent"),
        ([[[1, 0, 0], [1, 0, 0]], [[0, 1, 1], [0, 1, 0]]], "tangent"),
    ],
)
def test_modal_rom_rejects_invalid_trial_spaces(modes, message):
    with pytest.raises(ValueError, match=message):
        _solve_uniform_modal_pair(modes)
