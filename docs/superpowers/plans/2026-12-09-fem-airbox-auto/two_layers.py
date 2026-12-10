"""Reproduce the two-layer airbox example. Run with Python 3 and NumPy.

Each layer is a 200 x 100 x 4 nm rectangular prism. The gap is 4 nm and
both layers have prescribed magnetization +800 kA/m along z. Coordinates
are in nm, potentials in A, and magnetic fields in A/m.
"""

from itertools import combinations, permutations

import numpy as np
from numpy.polynomial.legendre import leggauss

NM = 1e-9
MS = 800_000.0
FACES = ((-6.0, -MS), (-2.0, MS), (2.0, -MS), (6.0, MS))
BODY_SPAN = np.array([200.0, 100.0, 12.0])


def open_potential_and_field(x, y, z, *, upper_sign=1):
    """Analytic Coulomb integrals of the four charged rectangular faces.

    All evaluation points in this example are away from the charged sheets.
    """
    x, y, z = np.broadcast_arrays(x, y, z)
    potential = np.zeros(x.shape)
    field = np.zeros(x.shape + (3,))
    for z_face, charge in FACES:
        if z_face > 0:
            charge *= upper_sign
        dz = z - z_face
        for i, edge_x in enumerate((-100.0, 100.0)):
            u = edge_x - x
            for j, edge_y in enumerate((-50.0, 50.0)):
                v = edge_y - y
                radius = np.hypot(np.hypot(u, v), dz)
                term_x = np.arcsinh(v / np.hypot(u, dz))
                term_y = np.arcsinh(u / np.hypot(v, dz))
                angle = np.arctan2(u * v, np.abs(dz) * radius)
                weight = charge * (-1) ** (i + j) / (4 * np.pi)
                potential += weight * (u * term_x + v * term_y - np.abs(dz) * angle)
                field[..., 0] += weight * term_x
                field[..., 1] += weight * term_y
                field[..., 2] += weight * np.sign(dz) * angle
    return potential * NM, field


def tetrahedron_quadrature(order):
    """Normalized volume-average quadrature in barycentric coordinates."""
    roots, weights = leggauss(order)
    unit = (roots + 1) / 2
    a, b, c = np.meshgrid(unit, unit, unit, indexing="ij")
    barycentric = np.stack(
        ((1-a)*(1-b)*(1-c), a, (1-a)*b, (1-a)*(1-b)*c), axis=-1
    ).reshape(-1, 4)
    tensor_weights = weights[:, None, None] * weights[None, :, None] * weights[None, None, :]
    volume_weights = (6 / 8 * tensor_weights * (1-a)**2 * (1-b)).ravel()
    np.testing.assert_allclose(volume_weights.sum(), 1)
    return barycentric, volume_weights


def interpolated_field(vertices, barycentric, order, potential_at):
    vertex_values = potential_at(vertices)
    edges = (vertices[1:] - vertices[0]) * NM
    if order == 1:
        return -np.linalg.solve(edges, vertex_values[1:] - vertex_values[0])
    if order != 2:
        raise ValueError("supported potential orders are 1 and 2")
    gradients = np.empty((4, 3))
    gradients[1:] = np.linalg.inv(edges).T
    gradients[0] = -gradients[1:].sum(axis=0)
    origin = vertex_values[0]
    result = ((4*barycentric-1) * (vertex_values-origin)) @ gradients
    pairs = list(combinations(range(4), 2))
    midpoints = np.array([(vertices[i]+vertices[j])/2 for i, j in pairs])
    for (i, j), value in zip(pairs, potential_at(midpoints)-origin):
        result += 4*value*(barycentric[:, i, None]*gradients[j] + barycentric[:, j, None]*gradients[i])
    return -result


def local_indicator(x_center, cube_side, quadrature, order):
    """Maximum field RMS interpolation error over the six tets in one cube."""
    barycentric, weights = quadrature
    errors = []
    for axes in permutations(range(3)):
        offsets = np.cumsum(np.eye(3)[list(axes)], axis=0)
        vertices = np.vstack((np.zeros(3), offsets))
        vertices = (vertices - 0.5) * cube_side + [x_center, 0.0, 0.0]
        estimated = interpolated_field(vertices, barycentric, order, lambda p: open_potential_and_field(*p.T)[0])
        points = barycentric @ vertices
        _, reference = open_potential_and_field(*points.T)
        squared_error = np.sum((reference - estimated)**2, axis=1)
        errors.append(np.sqrt(weights @ squared_error))
    return max(errors)


def harmonic_field_correction(padding, x_probes, modes_per_axis, quadrature_order, trace):
    """Evaluate -d_z(w) at (x,0,0) for Laplace's equation with Dirichlet data.

    Each face is expanded in a double sine series with a hyperbolic-sine
    extension in the normal direction. The six harmonic extensions add.
    """
    lengths = BODY_SPAN + 2 * padding
    roots, weights = leggauss(quadrature_order)
    unit = (roots + 1) / 2
    modes = np.arange(1, modes_per_axis + 1)
    projector = np.sin(np.pi * modes[:, None] * unit) * (weights / 2)
    hz = np.zeros(len(x_probes))
    for normal in range(3):
        u, v = [axis for axis in range(3) if axis != normal]
        ku = np.pi * modes[:, None] / lengths[u]
        kv = np.pi * modes[None, :] / lengths[v]
        k = np.hypot(ku, kv)
        face_u, face_v = np.meshgrid(
            (unit-0.5) * lengths[u], (unit-0.5) * lengths[v], indexing="ij"
        )
        for side in (-1, 1):
            coordinates = [None] * 3
            coordinates[u], coordinates[v] = face_u, face_v
            coordinates[normal] = np.full_like(face_u, side * lengths[normal] / 2)
            coefficients = 4 * (projector @ trace(*coordinates) @ projector.T)
            for index, x in enumerate(x_probes):
                point = (x, 0.0, 0.0)
                phase_u = ku * (point[u] + lengths[u] / 2)
                phase_v = kv * (point[v] + lengths[v] / 2)
                t = lengths[normal] / 2 + side * point[normal]
                # Stable evaluation of sinh(k*t)/sinh(k*L) and its derivative.
                decay = np.exp(-k * (lengths[normal]-t)) / (-np.expm1(-2*k*lengths[normal]))
                shape = decay * (-np.expm1(-2*k*t))
                if normal == 2:
                    derivative = side*k*decay*(1+np.exp(-2*k*t))*np.sin(phase_u)*np.sin(phase_v)
                elif u == 2:
                    derivative = shape*ku*np.cos(phase_u)*np.sin(phase_v)
                else:
                    derivative = shape*kv*np.sin(phase_u)*np.cos(phase_v)
                hz[index] -= np.sum(coefficients * derivative) / NM
    return hz


def main():
    # Check all three analytic field components against the potential gradient.
    probes = np.array([[98., 0.23, 0.33], [32., 22., 0.4]])
    _, field = open_potential_and_field(*probes.T)
    for axis in range(3):
        step = np.eye(3)[axis] * 1e-4
        plus, _ = open_potential_and_field(*(probes+step).T)
        minus, _ = open_potential_and_field(*(probes-step).T)
        np.testing.assert_allclose(-(plus-minus)/(2e-4*NM), field[:, axis], atol=0.02)

    print("Gap field variation over 1 nm [kA/m]")
    for x in (40., 98.):
        _, values = open_potential_and_field(np.array([x, x+1]), 0., 0.)
        print(f"x = {x:.0f} nm   |delta H_z| = {abs(np.diff(values[:, 2])[0])/1000:.5f}")

    _, antiparallel = open_potential_and_field(98., 0., 0., upper_sign=-1)
    np.testing.assert_allclose(antiparallel[2], 0, atol=1e-7)
    assert abs(antiparallel[0]) > 50_000
    print("Antiparallel H(x=98, y=z=0) [kA/m]", antiparallel / 1000)

    print("\nLocal field interpolation indicator [kA/m]")
    rules = [tetrahedron_quadrature(order) for order in (6, 10)]
    vertices = np.array([[0., 0., 0.], [1., 0., 1.], [0., 2., 0.], [0., 1., 3.]])
    barycentric, _ = rules[0]
    points = barycentric @ vertices
    def quadratic(p):
        return NM * (3 + p[:, 0]*p[:, 1] + p[:, 1]*p[:, 2] + p[:, 2]**2)
    exact = -np.column_stack((points[:, 1], points[:, 0]+points[:, 2], points[:, 1]+2*points[:, 2]))
    np.testing.assert_allclose(interpolated_field(vertices, barycentric, 2, quadratic), exact, atol=1e-11)
    for order in (1, 2):
        for x in (40., 98.):
            for side in (1., 0.5, 0.25, 0.125):
                coarse, fine = [local_indicator(x, side, rule, order) for rule in rules]
                np.testing.assert_allclose(coarse, fine, rtol=0, atol=0.1)
                print(f"P{order}   x = {x:.0f} nm   cube side = {side:g} nm   indicator = {fine/1000:.5f}")

    print("\nDirichlet box error, max sampled |delta H_z| [kA/m]")
    x_probes = np.arange(100, dtype=float)
    def boundary_mismatch(x, y, z):
        potential, _ = open_potential_and_field(x, y, z)
        return -potential

    for padding in (25., 50., 100., 150.):
        # A trace equal to z (in meters) must give a uniform correction of -1 A/m.
        check = harmonic_field_correction(padding, [0., 40., 98.], 52, 100, lambda x, y, z: z*NM)
        np.testing.assert_allclose(check, -1., rtol=0, atol=2e-6)
        coarse = harmonic_field_correction(padding, x_probes, 36, 78, boundary_mismatch)
        fine = harmonic_field_correction(padding, x_probes, 52, 100, boundary_mismatch)
        np.testing.assert_allclose(coarse, fine, rtol=0, atol=1.)
        print(f"padding = {padding:.0f} nm   max = {np.max(np.abs(fine))/1000:.5f}")


if __name__ == "__main__":
    main()
