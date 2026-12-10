"""Interpolation contracts for automatic FEM sizing."""

import numpy as np

from fullmag.meshing._field_mesh_size import (
    field_error_on_tetrahedra,
    texture_error_on_tetrahedra,
)


class QuadraticPotential:
    def sample(self, points):
        x, y, z = points.T
        return (3 + x*y + 2*y*z + 3*z*z,
                -np.column_stack((y, x + 2*z, 2*y + 6*z)))


def test_p2_recovers_affine_gradient_on_skew_tetrahedra():
    vertices = np.asarray([
        [(0, 0, 0), (2, 1, 0), (1, 0, 2), (0, 3, 1)],
        [(0.8, 0.1, 0), (1.2, 0, 0.2), (0.95, 0.8, 0.1), (0.9, 0.02, 0.5)],
    ])
    error, scale = field_error_on_tetrahedra(QuadraticPotential(), vertices)
    np.testing.assert_allclose(error, 0, atol=1e-12)
    assert np.all(scale > 0)


def test_uniform_texture_has_no_angle_or_exchange_error():
    vertices = np.asarray([[(0, 0, 0), (2, 1, 0), (1, 0, 2), (0, 3, 1)]]) * 1e-9

    def uniform(points):
        return np.broadcast_to([0.0, 0.0, 1.0], points.shape)

    angle, exchange_error, reference = texture_error_on_tetrahedra(uniform, vertices, 13e-12)
    np.testing.assert_allclose(angle, 0, atol=1e-10)
    np.testing.assert_allclose(exchange_error, 0, atol=1e-40)
    np.testing.assert_allclose(reference, 0, atol=1e-40)
