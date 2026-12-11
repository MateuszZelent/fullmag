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
    assert result.action_j_s == pytest.approx(3e-26 * (1 - np.cos(np.deg2rad(140))), rel=1e-12, abs=0)
    np.testing.assert_allclose(result.magnetization(phase), seed, atol=1e-12)
    assert result.relative_llg_residual < 1e-10


@pytest.mark.parametrize(
    "angle, target_factor, frequency",
    [(1e-11, 4.0, 1.0), (1e-5, 1.00001, 1.0), (1e-10, 1.0, 0.96),
     (np.pi - 1e-3, 1.0, 0.96), (np.pi - 1e-3, 0.99, 0.96)],
)
def test_larmor_action_and_frequency_are_relative_constraints(angle, target_factor, frequency):
    phase = 2 * np.pi * np.arange(64) / 64
    spin_weight = 3e-26
    # 1 - cos(theta) loses all significant digits for a narrow cone.
    target = spin_weight * 2 * np.sin(angle / 2)**2 * target_factor
    orbit = solve_conservative_orbit(
        lambda m, _: np.broadcast_to([0.0, 0.0, 1.0], m.shape),
        cone(phase, angle)[:, None, :], reference_m=[[0, 0, 1]],
        gamma0_m_per_a_s=1.0, spin_action_j_s=spin_weight,
        frequency_seed_rad_s=frequency, action_j_s=target, harmonics=2,
    )
    assert orbit.action_j_s == pytest.approx(target, rel=1e-9, abs=0)
    assert orbit.angular_frequency_rad_s == pytest.approx(1.0, rel=1e-10)
    assert orbit.relative_llg_residual < 1e-8


def test_tolerated_norm_roundoff_cannot_hide_the_antipode():
    seed = np.broadcast_to([0.0, 0.0, -1.0 + 5e-11], (32, 1, 3))
    with pytest.raises(ValueError, match="antipode"):
        solve(lambda m, _: np.zeros_like(m), seed, harmonics=2)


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
