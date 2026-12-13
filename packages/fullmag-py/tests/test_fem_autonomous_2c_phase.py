"""The leading unit multiplier alone cannot identify the physical tangent."""

import math

import numpy as np
import pytest

from examples.validation._fem_autonomous_2c_phase import _phase_line, phase_directions
from examples.validation.check_fem_autonomous_2c import BIAS, GAMMA, current_cpp


def test_projection_is_invariant_to_complex_phase_and_transform_normalization():
    matrix = np.array([[0, -0.5j], [0, -0.03]])
    for scale in [1.0, -1.0j, np.exp(0.37j) * 65.0]:
        report = _phase_line(matrix, scale * np.array([1.0, 0.0]))
        assert report["projection_error"] < 1e-14
        assert report["nearest_other_rate_over_omega"] == pytest.approx(0.03)


def test_close_to_neutral_but_wrong_direction_fails_projection():
    # The tangent residual norm is below 1e-8. Its one-percent leakage
    # outside the phase line is resolvable in the unmodified matrix.
    with pytest.raises(ValueError, match="does not span"):
        _phase_line(np.diag([0.0, -5e-7]), np.array([1.0, 0.01]))
    with pytest.raises(ValueError, match="single resolved"):
        _phase_line(np.array([[0.0, 1.0], [0.0, 0.0]]), np.array([1.0, 0.0]))


@pytest.mark.parametrize("origin", [-1.21, 0.0, 0.37])
def test_cpp_physical_phase_verifies_both_bands_and_signed_current(origin):
    u = 0.25
    radius = math.sqrt(1.0 - u**2)
    theta = origin + np.arange(32) * math.tau / 32
    spins = np.stack((radius * np.cos(theta), radius * np.sin(theta), np.full(32, u)), axis=1)
    omega = GAMMA * (BIAS + 4e4 * u)
    args = False, np.array([4e4]), np.zeros((1, 1)), 0.0, {
        "operator_phase_count": 33,
        "hill_harmonics": 3,
    }
    value = phase_directions(spins[:, None], omega, current_cpp(u), *args)
    assert [row["harmonics"] for row in value] == [3, 4]
    assert max(row["relative_tangent_residual"] for row in value) < 1e-12
    assert max(row["projection_error"] for row in value) < 1e-10
    with pytest.raises(ValueError, match="tangent fails"):
        phase_directions(spins[:, None], omega, -current_cpp(u), *args)
