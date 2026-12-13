"""Independent signed-current fold and generalized-direction regressions."""

import math

import numpy as np
import pytest

from examples.validation.check_fem_autonomous_2c import BIAS, GAMMA, current_cpp
from examples.validation.check_fem_autonomous_2c_fold import (
    J0,
    W0,
    RotatingCell,
    check_phase_sections,
)


def _cell(strength=8e5):
    # Two distinct volumes. The weighted exchange form is symmetric.
    return RotatingCell(strength * np.array([[-2, 2], [1, -1]]), [4e4, 4e4], [1e-26, 2e-26])


def _seed(u):
    return np.array([u, u, 0, 0, GAMMA * (BIAS + 4e4 * u) / W0]), current_cpp(u) / J0


def test_minimum_separates_phase_eigenvector_from_generalized_direction():
    cell = _cell()
    value, _ = cell.correct(_seed(0.10), _seed(0.06))
    result = cell.certify(value)
    assert result["current_a_per_m2"] == pytest.approx(current_cpp(1 / 12), rel=1e-11)
    assert result["curvature_a_per_m2"] > 0
    assert result["other_modes"] == 2
    assert result["jordan_error"] < 1e-9
    assert result["phase_shear"] > 1
    # Loss of exchange produces independent oscillators and a larger kernel.
    with pytest.raises(ValueError, match="one simple kernel"):
        _cell(0).certify(value)
    # A sampled solution of the orbit equations alone cannot certify a fold.
    wrong, j = _seed(0.10)
    with pytest.raises(ValueError, match="one simple kernel"):
        cell.certify(np.r_[wrong, j, value[cell.dim + 1 :]])


def test_nodal_border_derivative_away_from_a_synchronous_orbit():
    cell = _cell()
    z = np.array([0.12, 0.07, 0.01, 0.04, 0.61, -1.02, 0.9, 1.1, 0.08, -0.02, 0.4])
    direction = np.cos(np.arange(len(z)))
    h = 2e-6
    numerical = (cell.equations(z + h * direction) - cell.equations(z - h * direction)) / (2 * h)
    np.testing.assert_allclose(cell.derivative(z) @ direction, numerical, rtol=2e-6, atol=1e-8)
    with pytest.raises(ValueError, match="indistinguishable"):
        cell.correct(_seed(0.10), _seed(0.10))


def test_axial_phase_section_allows_global_time_translation_only():
    phases = math.tau * np.arange(32) / 32
    u = np.array([0.1, 0.08, 0.06])[:, None, None]
    volume = [1.0, 3.0]

    def frames(offset):
        phi = phases[None, :, None] + np.asarray(offset)[:, None, None] + np.array([0.04, -0.01])
        r = np.sqrt(1 - u**2)
        return np.stack((r * np.cos(phi), r * np.sin(phi), np.broadcast_to(u, phi.shape)), axis=-1)

    for shift in (0.0, 0.31, -1.21, math.pi - 1.0e-7):
        assert check_phase_sections(frames([shift] * 3), volume) < 1.0e-14
    with pytest.raises(ValueError, match="phase section drifts"):
        check_phase_sections(frames([0.0, 0.017, 0.0]), volume)
    with pytest.raises(ValueError, match="phase orientation"):
        check_phase_sections(frames([0.0, math.pi, 0.0]), volume)
