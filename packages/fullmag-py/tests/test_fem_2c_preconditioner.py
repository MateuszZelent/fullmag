"""CPP conditioning with a signed current and a phase/continuation border."""

import numpy as np
import pytest

from examples.validation.analyze_fem_2c_preconditioner import RotatingProduct, secant
from examples.validation.check_fem_autonomous_2c import BIAS, GAMMA, current_cpp
from examples.validation.check_fem_autonomous_2c_fold import J0, W0, RotatingCell


def state(u):
    return np.array([u, u, 0, 0, GAMMA * (BIAS + 4e4 * u) / W0]), current_cpp(u) / J0


def test_phase_and_current_border_removes_a_simple_fold_kernel():
    tangent = secant(state(0.13), state(0.10))
    cell = RotatingCell(8e5 * np.array([[-2, 2], [1, -1]]), [4e4, 4e4], [1e-26, 2e-26])
    product = RotatingProduct(cell, state(1 / 12), tangent, 3)
    dc = product.dc()
    assert np.linalg.matrix_rank(dc[:-1, :-1]) == len(dc) - 2
    assert np.linalg.matrix_rank(dc) == len(dc)
    with pytest.raises(ValueError, match="indistinguishable"):
        secant(state(0.1), state(0.1))


@pytest.mark.parametrize("k", [1, 3, 7])
def test_full_harmonic_action_and_inverse_including_phase_shift_and_signed_current(k):
    cell = RotatingCell(8e5 * np.array([[-2, 2], [1, -1]]), [4e4, 3e4], [1e-26, 2e-26])
    tangent = secant(state(0.13), state(0.1))
    # Exercise all columns off the circular solution, including unequal azimuths.
    orbit = (np.array([0.14, 0.10, 0.17, 0.18, 0.65]), -1.02)
    product = RotatingProduct(cell, orbit, tangent, k)
    inverse, stored = product.inverse()
    rhs = np.random.default_rng(42).standard_normal(inverse.shape[0])
    assert product.difference_error(rhs) < 1e-8
    np.testing.assert_allclose(
        inverse @ (product.operator @ rhs), rhs, atol=1e-10, rtol=0
    )
    assert stored < rhs.size**2 * 8
