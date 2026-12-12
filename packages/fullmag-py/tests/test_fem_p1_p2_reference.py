"""Exercise the independent Dirichlet assembly and Cartesian orbit reference."""

from itertools import combinations
import math

import numpy as np
import pytest

from examples.validation._fem_p1_p2_reference import assemble
from examples.validation._fem_autonomous_2c_demag import align, collocation, direct


def tetrahedron():
    # Four P1 cells sharing the centroid of the right tetrahedron.
    xyz = np.vstack((np.zeros((1, 3)), np.eye(3), np.full((1, 3), 0.25)))
    boundary = np.array(list(combinations(range(4), 3)))
    cells = np.column_stack((boundary, np.full(4, 4)))
    return dict(
        nodes=xyz.tolist(),
        cells=dict(nodes=cells.ravel().tolist()),
        element_markers=[1] * 4,
        facets=dict(nodes=boundary.ravel().tolist()),
        boundary_markers=[99] * 4,
    )


def test_p2_zero_trace_annihilates_divergence_free_magnetization():
    # The entire box is magnetic here. For zero test trace, the magnetostatic
    # right hand side is exactly minus the divergence pairing.
    mesh = tetrahedron()
    op, ids, volume, sizes = assemble(mesh, 2.0, 1e-6)
    assert sizes == (5, 4, 4, 5, 5, 5)  # interior vertex and four radial edges
    assert np.array_equal(ids, np.arange(5))
    assert math.isclose(sum(volume), 1.0 / 6.0)
    ex, dem, _ = op(0.0)
    xyz = np.array(mesh["nodes"])
    uniform = np.tile([0.0, 0.0, 1.0], 5)
    rotation = np.cross(xyz, [0.0, 0.0, 1.0]).ravel()
    assert np.max(abs(ex @ uniform)) < 1e-12
    assert np.max(abs(dem @ uniform)) < 1e-12
    assert np.max(abs(dem @ rotation)) < 1e-12
    m = xyz.ravel()
    # Positive divergence produces a strictly negative magnetic work integral.
    assert (np.repeat(volume, 3) * m) @ (dem.real @ m) < -1e-4
    twice, _, _, _ = assemble(mesh, 4.0, 1e-6)
    ex2, dem2, _ = twice(0.0)
    np.testing.assert_allclose(dem2, 2 * dem, atol=1e-13)
    np.testing.assert_allclose(ex2, 0.5 * ex, atol=1e-13)


def test_finite_mesh_rejects_bloch_or_incomplete_dirichlet_boundary():
    mesh = tetrahedron()
    op, _, _, _ = assemble(mesh, 2.0, 1e-6)
    with pytest.raises(ValueError, match="nonzero Bloch"):
        op(1e-25)
    mesh["boundary_markers"][1] = 1
    with pytest.raises(ValueError, match="exterior"):
        assemble(mesh, 2.0, 1e-6)


def test_cartesian_reference_matches_an_exact_attracting_cycle():
    # x' + iy' = (lambda(z-z0) + i*frequency)(x + iy), with |m|=1.
    # delta_z' = -lambda*(1-z0^2)/z0 * delta_z.
    z0 = 0.8
    rate = 0.15
    omega = 1.07

    def motion(m):
        x, y, z = np.moveaxis(m, -1, 0)
        a = rate * (z - z0)
        return np.stack((a * x - omega * y, omega * x + a * y, -a * (x * x + y * y) / z), axis=-1)

    traj, w, defect = collocation(motion, 1, ngrid=13)
    assert abs(w - omega) < 1e-10 and defect < 1e-10
    phi = math.tau * np.arange(32) / 32
    expected = np.stack((0.6 * np.cos(phi + 2), 0.6 * np.sin(phi + 2), np.full(32, z0)), axis=-1)[
        :, None, :
    ]
    np.testing.assert_allclose(align(traj, expected)(phi), expected, atol=1e-10, rtol=0.0)
    mu, leak = direct(traj, motion, w)
    assert leak < 1e-8
    np.testing.assert_allclose(
        mu, [1.0, np.exp(-math.tau * rate * (1 - z0 * z0) / (omega * z0))], rtol=1e-8
    )
    with pytest.raises(ValueError, match="odd grid"):
        collocation(motion, 1, ngrid=10)
    with pytest.raises(ValueError, match="harmonic"):
        align(traj, np.zeros_like(expected))
