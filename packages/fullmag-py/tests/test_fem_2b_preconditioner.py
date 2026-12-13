"""Independent checks for the fixed-frequency forced Gilbert product."""

import numpy as np
import pytest

pytest.importorskip("scipy")
from examples.validation.analyze_fem_2b_preconditioner import DrivenProduct


def operators():
    # A nonuniform spatial coupling that does not commute with the local rotation.
    exchange = 2.0e6 * np.kron([[-1.0, 1.0], [1.0, -1.0]], np.eye(3))
    row = np.array([3.0, 1.0, -2.0, 0.0, -1.0, 2.0])
    demag = -8.0e3 * np.outer(row, row)
    return exchange, demag


@pytest.mark.parametrize("k", [1, 3, 5])
def test_frozen_operator_inverts_all_real_harmonic_pairs(k):
    m = np.zeros((32, 2, 3))
    m[:, :, 2] = 1.0
    product = DrivenProduct(m, *operators(), k)
    direction = np.random.default_rng(42).standard_normal(product.n)
    rhs = product.apply(direction)
    np.testing.assert_allclose(product.inverse(True) @ rhs, direction, atol=1e-12, rtol=1e-12)
    assert np.linalg.norm(product.inverse(False) @ rhs - direction) > 1e-3


def test_driven_variation_includes_moving_projection_and_induced_field():
    phase = np.arange(32)[:, None] * np.pi / 16 + np.array([0.3, -0.81])
    q = np.stack(
        (0.2 * np.cos(phase) + 0.04, 0.28 * np.sin(phase) - 0.02 * np.cos(3 * phase)), axis=-1
    )
    m = np.concatenate((q, np.sqrt(1.0 - np.sum(q * q, axis=-1, keepdims=True))), axis=-1)
    product = DrivenProduct(m, *operators(), 3)
    info = product.probe(793)
    assert info["dimension"] == 28
    assert info["directional_error"] < 1.0e-8
    assert info["gmres"]["exchange_poisson"]["true_residual"] < 1.0e-9

    m[:, :, 2] *= -1
    with pytest.raises(ValueError, match="north"):
        DrivenProduct(m, *operators(), 3)
