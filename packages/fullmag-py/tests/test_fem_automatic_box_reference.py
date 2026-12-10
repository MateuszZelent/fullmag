"""Check the rectangular reference against independent face quadrature."""
import numpy as np
import pytest

from fullmag.meshing._box_reference import UniformBoxReference


def _quadrature(bounds, magnetization, probes):
    q, weights = np.polynomial.legendre.leggauss(40)
    low, high = bounds
    potential = np.zeros(len(probes))
    field = np.zeros_like(probes)
    for normal in range(3):
        a, b = [axis for axis in range(3) if axis != normal]
        ranges = high - low
        for sign, value in ((-1., low[normal]), (1., high[normal])):
            points = np.full((40, 40, 3), value)
            points[:, :, a] = low[a] + (q + 1.)[:, None] * ranges[a] / 2.
            points[:, :, b] = low[b] + (q + 1.)[None, :] * ranges[b] / 2.
            delta = probes[:, None, None] - points[None]
            radius = np.linalg.norm(delta, axis=-1)
            charge = sign * magnetization[normal] * ranges[a] * ranges[b] / (16. * np.pi)
            w = charge * np.outer(weights, weights)
            potential += np.einsum("ij,pij->p", w, 1. / radius)
            field += np.einsum("ij,pij,pijd->pd", w, 1. / radius**3, delta)
    return potential, field


def test_box_reference_thin_cofeb_potential_and_field():
    half = 0.5e-9 * np.array([2300., 700., 1.7])
    bounds = np.array([-half, half])
    magnetization = np.array([2.1e5, -4.7e5, 1.0e5])
    probes = 1e-6 * np.array([[0.2, 0.1, 0.35], [1.4, -0.3, -0.4],
                             [-1.6, 0.62, 0.16], [0.8, -0.58, -0.25]])
    ref = UniformBoxReference(*bounds, magnetization)
    expected_phi, expected_H = _quadrature(bounds, magnetization, probes)
    phi, field = ref.sample(probes)
    np.testing.assert_allclose(phi, expected_phi, atol=1e-13, rtol=2e-8)
    np.testing.assert_allclose(field, expected_H, atol=1e-6, rtol=2e-8)
    assert np.isfinite(ref.potential(bounds)).all()
    with pytest.raises(ValueError, match="charged Box edge"):
        ref.sample(bounds)


def test_normal_field_at_center_of_thin_box():
    a, b, d = 0.5e-9 * np.array([2300., 700., 1.7])
    ms = 521_000.
    ref = UniformBoxReference((-a, -b, -d), (a, b, d), (0., 0., ms))
    phi, field = ref.sample(np.zeros((1, 3)))
    nz = 2. * np.arctan2(a * b, d * np.sqrt(a*a+b*b+d*d)) / np.pi
    np.testing.assert_allclose(phi, 0., atol=1e-14)
    np.testing.assert_allclose(field[0], [0., 0., -ms * nz], atol=1e-7)
