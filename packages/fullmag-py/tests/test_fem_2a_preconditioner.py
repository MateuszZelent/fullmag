"""Directional and linear residuals on a nonuniform two-node exchange problem."""

import numpy as np
import pytest

pytest.importorskip("scipy")
from examples.validation.analyze_fem_2a_preconditioner import UniformTangent


@pytest.mark.parametrize("phase,k", [(0.0, 1), (0.73, 3), (-1.25, 4)])
def test_exact_matrix_free_tangent_and_frozen_metric(phase, k):
    cone = 0.65
    m = np.array(
        [np.sin(cone) * np.cos(phase), np.sin(cone) * np.sin(phase), np.cos(cone)]
    )
    masses = np.array([1.0, 3.0])
    exchange = 27.0 * np.array([[1.0, -1.0], [-1.0, 1.0]]) / masses[:, None]
    data = UniformTangent(m, masses, exchange, k).probe(785)
    assert data["dimension"] == 4 * (2 * k + 1) + 2
    assert data["directional_error"] < 1e-8
    block = data["gmres"]["frozen_metric"]
    assert block["status"] == 0
    assert block["true_residual"] < 1.0e-9
    assert block["iterations"] < data["gmres"]["none"]["iterations"]
