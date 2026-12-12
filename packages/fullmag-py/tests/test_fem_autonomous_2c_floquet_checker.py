"""Independent LLGS tangent dynamics and acceptance gates for FEM Tier 3."""

import math

import numpy as np
import pytest

from examples.validation.check_fem_autonomous_2c import (
    BIAS,
    current_cpp,
    gilbert,
    sot_solution,
)
from examples.validation.check_fem_autonomous_2c_floquet import (
    compare_spectrum,
    reference_spectrum,
    uniform_generator,
)


@pytest.mark.parametrize("sot", [False, True])
def test_cartesian_jacobian_includes_spin_efficiency_and_damping(sot):
    # A probe with three nonzero components moves through both the polar
    # dependence of the Slonczewski efficiency and the Gilbert conversion.
    m = np.array([0.3, -0.5, math.sqrt(0.66)])
    h_k = -4e4 if sot else 4e4
    j = sot_solution()[1] if sot else current_cpp(m[2])
    h = np.array([8e3, 0.0, BIAS + h_k * m[2]])
    rates = np.array([0.0, -7.3e5, -4.7e7])
    trial = np.cross(m, [0.2, 0.3, 0.5])
    observed = uniform_generator(m, h, h_k, j, sot, rates) @ trial
    for value, slope in zip(observed, rates, strict=True):
        dh = slope * trial + np.array([0.0, 0.0, h_k * trial[2]])
        step = 1e-24
        velocity, _ = gilbert(m + 1j * step * trial, h + 1j * step * dh, j, sot)
        np.testing.assert_allclose(
            value, velocity.imag / step, rtol=5.0e-14, atol=5.0e-5
        )


@pytest.mark.parametrize("u,sign", [(0.25, -1), (0.03, 1)])
def test_direct_time_map_and_rotating_frame_agree_on_both_sides_of_the_fold(u, sign):
    # Four distinct exchange modes, each with a two-dimensional tangent space.
    exchange = 1.7e5 * np.array(
        [
            [-1.0, 1.0, 0.0, 0.0],
            [1.0, -2.0, 1.0, 0.0],
            [0.0, 1.0, -2.0, 1.0],
            [0.0, 0.0, 1.0, -1.0],
        ]
    )
    omega, exact, error, leak = reference_spectrum(
        current_cpp(u), False, np.full(4, 4.0e4), exchange, 0.0, u, True
    )
    assert error < 1.0e-8 and leak < 1.0e-8

    def spectrum(values):
        exponents = np.log(values.astype(complex)) * omega / math.tau

        def pairs(x):
            return np.stack((x.real, x.imag), axis=-1).tolist()

        return {
            "analysis": {
                "multipliers": pairs(values),
                "exponents_per_s": pairs(exponents),
                "goldstone_multiplier_distance": float(min(abs(values - 1.0))),
                "max_growth_per_s": max(exponents.real),
                "growth_sign_resolution_per_s": 1.0,
            }
        }

    result = compare_spectrum(spectrum(exact[::-1]), exact, omega)
    assert sign * result["transverse_growth_per_s"] > 1.0e6
    wrong = exact.copy()
    wrong[3] = wrong[2]
    with pytest.raises(ValueError, match="independent spectral solve"):
        compare_spectrum(spectrum(wrong), exact, omega)
    wrong = exact.copy()
    wrong[int(np.argmin(abs(exact - 1.0)))] = 0.99
    with pytest.raises(ValueError, match="neutral phase"):
        compare_spectrum(spectrum(wrong), exact, omega)
