"""Reference fields in Bloch sectors for a layered film and finite-angle orbits."""

import numpy as np
import pytest
from scipy.integrate import solve_ivp

from fullmag.analysis.nonlinear_eigenmodes import solve_conservative_orbit
from fullmag.analysis.nonlinear_spin_wave_film import LayeredFilmField


GAMMA = 2.21e5
MU0 = 4e-7 * np.pi


def test_dc_demagnetization_and_off_diagonal_bloch_signs() -> None:
    film = LayeredFilmField(
        [[0, 3e-9], [4e-9, 6e-9]], [800e3, 500e3],
        k_rad_per_m=[1e8, 0],
    )
    phase = 2 * np.pi * np.arange(64) / 64
    m = np.zeros((len(phase), 2, 3))
    m[:, 0, 2] = 0.1 + np.cos(phase) + 0.2 * np.cos(2 * phase)
    field = film(m, phase)
    for h, amplitude in ((1, 1.0), (2, 0.2)):
        k = h * 1e8
        transfer = ((1 - np.exp(-k * 2e-9)) * (1 - np.exp(-k * 3e-9))
                    * np.exp(-k * 1e-9) / (2 * k * 2e-9))
        expected_sine = -800e3 * amplitude * transfer
        expected_cosine = -expected_sine
        assert np.mean(field[:, 1, 0] * np.sin(h * phase)) * 2 == pytest.approx(expected_sine)
        assert np.mean(field[:, 1, 2] * np.cos(h * phase)) * 2 == pytest.approx(expected_cosine)
    np.testing.assert_allclose(field.mean(axis=0), [[0, 0, -80e3], [0, 0, 0]], atol=1e-10)


def test_open_film_demag_is_reciprocal_in_volume_metric():
    bounds = [[0, 3e-9], [3e-9, 4e-9], [6e-9, 10e-9]]
    ms = np.array([800e3, 500e3, 600e3])
    film = LayeredFilmField(bounds, ms, k_rad_per_m=[-7e7, 9e7])
    phase = 2 * np.pi * np.arange(65) / 65
    rng = np.random.default_rng(42)
    a, b = rng.normal(size=(2, len(phase), 3, 3))
    weights = ms * np.diff(bounds).ravel()
    assert np.einsum("pni,pni,n->", a, film(b, phase), weights) == pytest.approx(
        np.einsum("pni,pni,n->", b, film(a, phase), weights), rel=5e-14,
    )


@pytest.mark.parametrize("samples", [31, 32])
@pytest.mark.parametrize("signed_k", [-1.0, 1.0])
def test_nonuniform_stack_matches_direct_pairwise_green_function(samples, signed_k) -> None:
    # Direct pairwise integrals, independent of any recursive propagation.
    rng = np.random.default_rng(216)
    widths = rng.uniform(0.3e-9, 3e-9, 37)
    gaps = rng.uniform(0, 2e-9, len(widths) - 1)
    gaps[::3] = 0.0
    bounds = []
    start = 0.0
    for i, width in enumerate(widths):
        bounds.append((start, start + width))
        if i < len(gaps):
            start = bounds[-1][1] + gaps[i]
    lower, upper = np.asarray(bounds).T
    ms = rng.uniform(3e5, 1.0e6, len(widths))
    k = signed_k * np.array([3e7, -4e7])
    unit_k = k / np.linalg.norm(k)
    film = LayeredFilmField(bounds, ms, k_rad_per_m=k)
    phase = 2 * np.pi * np.arange(samples) / samples
    m = rng.normal(size=(samples, len(widths), 3))
    coefficients = np.fft.rfft(m * ms[:, None], axis=0)
    expected = np.zeros_like(coefficients)
    expected[0, :, 2] = -coefficients[0, :, 2]
    distance = np.maximum(lower[:, None] - upper, lower - upper[:, None])
    orientation = np.sign(lower[:, None] - lower)
    for h in range(1, len(coefficients)):
        q = h * np.linalg.norm(k)
        x = q * widths
        factor = -np.expm1(-x)
        tensor = np.outer(factor / (2 * x), factor) * np.exp(-q * distance)
        np.fill_diagonal(tensor, 1 - factor / x)
        skew = tensor * orientation if 2 * h != samples else np.zeros_like(tensor)
        longitudinal = coefficients[h, :, :2] @ unit_k
        normal = coefficients[h, :, 2]
        expected[h, :, :2] = (
            -(tensor @ longitudinal) + 1j * (skew @ normal)
        )[:, None] * unit_k
        expected[h, :, 2] = tensor @ normal - normal + 1j * (skew @ longitudinal)
    np.testing.assert_allclose(
        film(m, phase), np.fft.irfft(expected, n=samples, axis=0), rtol=2e-12, atol=6e-9,
    )


def test_small_normal_self_field_does_not_cancel_at_large_k_thickness() -> None:
    # N_zz = (1 - exp(-x))/x should not be reconstructed as 1 - N_ll.
    x = 1e5
    ms = 731253.7
    film = LayeredFilmField([[0, 1e-4]], ms, k_rad_per_m=[1e9, 0])
    phase = 2 * np.pi * np.arange(4) / 4
    m = np.zeros((4, 1, 3))
    m[:, 0, 2] = [1, 0, -1, 0]
    expected = -(ms / x) * m
    np.testing.assert_allclose(film(m, phase), expected, rtol=1e-14, atol=0)


def test_unequal_exchange_fluxes_balance_and_stop_at_a_spacer() -> None:
    bounds = [[0, 1e-9], [1e-9, 3e-9], [4e-9, 5e-9]]
    ms = np.array([8e5, 3e5, 5e5])
    exchange = np.array([8e-12, 4e-12, 6e-12])
    film = LayeredFilmField(bounds, ms, exchange_j_per_m=exchange, include_demag=False)
    phase = 2 * np.pi * np.arange(5) / 5
    m = np.broadcast_to(np.eye(3), (5, 3, 3))
    field = film(m, phase)
    flux = 2 * (m[:, 1] - m[:, 0]) / (1e-9 / exchange[0] + 2e-9 / exchange[1])
    weighted_field = field * (MU0 * ms * np.diff(bounds).ravel() / 2)[:, None]
    np.testing.assert_allclose(weighted_field[:, 0], flux, rtol=1e-14)
    np.testing.assert_allclose(weighted_field[:, 1], -flux, rtol=1e-14)
    np.testing.assert_array_equal(field[:, 2], 0)


def test_film_out_of_plane_finite_angle_kittel() -> None:
    phase = 2 * np.pi * np.arange(64) / 64
    theta, ms, bias = np.pi / 3, 5e5, 7e5
    seed = np.stack((np.sin(theta) * np.cos(phase), np.sin(theta) * np.sin(phase),
                     np.full_like(phase, np.cos(theta))), axis=-1)[:, None, :]
    film = LayeredFilmField([[0, 5e-9]], ms, bias_a_per_m=[0, 0, bias])
    result = solve_conservative_orbit(
        film, seed, reference_m=[[0, 0, 1]], gamma0_m_per_a_s=GAMMA,
        spin_action_j_s=MU0 * ms * 5e-27 / GAMMA,
        frequency_seed_rad_s=GAMMA * (bias - ms), harmonics=3,
    )
    assert result.angular_frequency_rad_s == pytest.approx(GAMMA * (bias - ms * np.cos(theta)))


@pytest.mark.parametrize("signed_k", [-1e8, 1e8])
def test_interfacial_dmi_has_the_correct_signed_finite_angle_shift(signed_k) -> None:
    phase = 2 * np.pi * np.arange(64) / 64
    theta, ms, bias, dmi = np.pi / 3, 5e5, 4e5, 1e-3
    seed = np.stack((np.sin(theta) * np.sin(phase), np.full_like(phase, np.cos(theta)),
                     np.sin(theta) * np.cos(phase)), axis=-1)[:, None, :]
    film = LayeredFilmField(
        [[0, 5e-9]], ms, k_rad_per_m=[signed_k, 0], bias_a_per_m=[0, bias, 0],
        d_ind_j_per_m2=dmi, include_demag=False,
    )
    result = solve_conservative_orbit(
        film, seed, reference_m=[[0, 1, 0]], gamma0_m_per_a_s=GAMMA,
        spin_action_j_s=MU0 * ms * 5e-27 / GAMMA,
        frequency_seed_rad_s=GAMMA * bias, harmonics=3,
    )
    expected = GAMMA * (bias - 2 * dmi * signed_k * np.cos(theta) / (MU0 * ms))
    assert result.angular_frequency_rad_s == pytest.approx(expected, rel=1e-11)


def test_finite_k_dipole_exchange_film_against_full_supercell_dynamics() -> None:
    thickness, ms, bias, ex, k = 5e-9, 400e3, 900e3, 1.6e-12, 1.6e8
    phase = 2 * np.pi * np.arange(96) / 96
    angle = np.deg2rad(40)
    seed = np.stack((np.sin(angle) * np.cos(phase), np.sin(angle) * np.sin(phase),
                     np.full_like(phase, np.cos(angle))), axis=-1)[:, None, :]
    field_options = dict(k_rad_per_m=[k, 0], bias_a_per_m=[0, 0, bias], exchange_j_per_m=ex)
    base = LayeredFilmField([[0, thickness]], ms, **field_options, include_demag=False)
    film = LayeredFilmField([[0, thickness]], ms, **field_options)
    weights = film.spin_action_j_s(1e-18, GAMMA)
    frequency = GAMMA * (bias + 2 * ex * k**2 * np.cos(angle) / (MU0 * ms))
    for scale in np.linspace(0.2, 1, 5):
        def homotopy(m, phase):
            baseline = base(m, phase)
            return baseline + scale * (film(m, phase) - baseline)

        orbit = solve_conservative_orbit(
            homotopy, seed, reference_m=[[0, 0, 1]], gamma0_m_per_a_s=GAMMA,
            spin_action_j_s=weights, frequency_seed_rad_s=frequency, harmonics=17,
        )
        seed = orbit.magnetization(phase)
        frequency = orbit.angular_frequency_rad_s
    assert np.ptp(seed[:, 0, 2]) > 1e-3

    # Integrate all spins on a periodic spatial supercell with a separately
    # built diagonal film tensor. The time integrator assumes no travelling phase.
    cells = 49
    spatial_phase = 2 * np.pi * np.arange(cells) / cells
    q = k * abs(np.fft.fftfreq(cells, 1.0 / cells))
    x = q[1:] * thickness
    longitudinal = np.r_[0, 1 - (1 - np.exp(-x)) / x]
    demag = np.stack((longitudinal, np.zeros_like(q), 1 - longitudinal), axis=-1)
    operator = -(ms * demag + (2 * ex * q**2 / (MU0 * ms))[:, None]) / bias

    def scaled_llg(_, state):
        m = state.reshape(cells, 3)
        field = np.fft.ifft(operator * np.fft.fft(m, axis=0), axis=0).real + [0, 0, 1]
        return -np.cross(m, field).ravel()

    initial = orbit.magnetization(spatial_phase).ravel()
    time_scale = GAMMA * bias
    trajectory = solve_ivp(
        scaled_llg, (0, orbit.period_s * time_scale), initial,
        method="DOP853", rtol=2e-12, atol=1e-14,
    )
    assert trajectory.success
    phase_offsets = trajectory.t[None, :] * frequency / time_scale
    expected = orbit.magnetization((phase_offsets.T + spatial_phase).ravel())
    np.testing.assert_allclose(trajectory.y.T, expected.reshape(-1, cells * 3), atol=2e-8, rtol=0)
