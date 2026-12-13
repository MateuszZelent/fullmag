"""The leading unit multiplier alone cannot identify the physical tangent."""

import math

import numpy as np
import pytest

from examples.validation._fem_autonomous_2c_phase import _phase_line, phase_directions
from examples.validation._fem_hill_subspaces import _assignment, _refinement
from examples.validation.check_fem_autonomous_2c import ALPHA, BIAS, GAMMA, current_cpp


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
    rate = ALPHA * (1 - u**2) / (1 + ALPHA**2) * (GAMMA * 4e4 - 3 * omega / (5 - 3 * u))
    args = False, np.array([4e4]), np.zeros((1, 1)), 0.0, {
        "operator_phase_count": 33,
        "hill_harmonics": 3,
        "exponents_per_s": [[0.0, 0.0], [rate, 0.0]],
        "multipliers": [[1.0, 0.0], [math.exp(rate * math.tau / omega), 0.0]],
    }
    value = phase_directions(spins[:, None], omega, current_cpp(u), *args)
    assert [row["harmonics"] for row in value] == [3, 4]
    assert max(row["relative_tangent_residual"] for row in value) < 1e-12
    assert value[-1]["refinement"]["ranks"] == [1, 1]
    assert value[-1]["refinement"]["max_sine"] <= 1e-8
    assert max(row["projection_error"] for row in value) < 1e-10
    with pytest.raises(ValueError, match="tangent fails"):
        phase_directions(spins[:, None], omega, -current_cpp(u), *args)


def test_phase_direction_rejects_replaced_transverse_pair():
    u = 0.25
    radius = math.sqrt(1.0 - u**2)
    theta = np.arange(32) * math.tau / 32
    spins = np.stack((radius * np.cos(theta), radius * np.sin(theta), np.full(32, u)), axis=1)
    omega = GAMMA * (BIAS + 4e4 * u)
    analysis = {
        "operator_phase_count": 33,
        "hill_harmonics": 3,
        "exponents_per_s": [[0.0, 0.0], [0.0, 0.0]],
        "multipliers": [[1.0, 0.0], [1.0, 0.0]],
    }
    with pytest.raises(ValueError, match="match"):
        phase_directions(
            spins[:, None], omega, current_cpp(u), False, np.array([4e4]),
            np.zeros((1, 1)), 0.0, analysis,
        )


def _multiplet(mixing=None, offset=50_000):
    # Equal folded frequency, two coincident carriers and one distant one.
    rates = np.array([-0.01, -0.01, -0.01 + 1j * offset])
    left = np.zeros((5, 4, 3), dtype=complex)
    left[2, :3] = np.eye(3)
    right = np.zeros((7, 4, 3), dtype=complex)
    right[3] = left[2]
    if mixing is not None:
        right[3, :2, :2] = mixing
    return (rates, left), (rates[[2, 1, 0]], right[:, :, [2, 1, 0]])


def test_full_hill_subspace_accepts_rotated_and_distant_carriers():
    pair = _multiplet(np.array([[1.0, 1j], [1j, 1.0]]) / math.sqrt(2.0))
    comparison = _refinement(*pair)
    assert comparison["ranks"] == [3]
    assert comparison["max_sine"] < 1e-14
    assert comparison["min_common_power"] == pytest.approx(1.0)


def test_full_hill_subspace_rejects_lost_rank_and_polarization():
    with pytest.raises(ValueError, match="rank"):
        _refinement(*_multiplet([[1.0, 1.0], [0.0, 0.0]]))
    left, right = _multiplet()
    right[1][3, :, 0] = [0.0, 0.0, 0.0, 1.0]
    with pytest.raises(ValueError, match="polarization"):
        _refinement(left, right)
    left, right = _multiplet()
    right[1][3, :, 0] = 0.0
    right[1][0, :, 0] = [0.0, 0.0, 1.0, 0.0]
    with pytest.raises(ValueError, match="common support"):
        _refinement(left, right)


def test_full_hill_comparison_cannot_reuse_one_line_twice():
    target = np.array([-0.03, -0.03])
    with pytest.raises(ValueError, match="match"):
        _assignment(target, np.array([-0.03, -0.04]))
    with pytest.raises(ValueError, match="match"):
        _assignment(target, target[:1])
    assigned, error = _assignment(target, target + [1j, -2j])
    assert sorted(assigned) == [0, 1]
    assert error == pytest.approx(0.0)


def test_full_hill_subspace_requires_an_isolated_cluster():
    left, right = _multiplet()
    rates = np.array([0.0, 0.9e-8, 1.8e-8])
    with pytest.raises(ValueError, match="ambiguous"):
        _refinement((rates, left[1]), (rates, right[1]))
