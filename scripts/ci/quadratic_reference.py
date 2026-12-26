"""Direct SI reference for the two small curved FEM fixtures in physics note 0700.

This module deliberately has no dependency on Fullmag. It assembles the weak
operators on the same cells, eliminating the Dirichlet potential directly.
"""
from itertools import combinations, permutations, product

import numpy as np
from numpy.linalg import norm, solve
from scipy.sparse import coo_matrix
from scipy.sparse.linalg import splu
from scipy.spatial import ConvexHull

mu = 4e-7 * np.pi
Ms = 400e3
A = 8e-12
gamma = 193.6e9
freq = 14.263e9
w = 2 * np.pi * freq
alpha = 0.008
amp = 0.7734693876390623
ij = np.array(list(combinations(range(4), 2)))
g = np.vstack((-np.ones(3), np.eye(3)))


def unit(x):
    return x / norm(x, axis=-1, keepdims=True)


def _ball():
    # An icosahedral shell and two conforming layers of air.
    tau = (1 + np.sqrt(5)) / 2
    directions = unit(np.array([
        np.roll([a, b * tau, 0], k) for a, b, k in product([1., -1.], [1., -1.], range(3))
    ]))
    faces = np.sort(ConvexHull(directions).simplices, axis=1)
    points = np.vstack((np.zeros((1, 3)), 15 * directions, 41 * directions, 80 * directions))
    magnetic = np.c_[np.zeros(len(faces), int), 1 + faces]
    cells = list(magnetic)
    for base in (1, 13):
        for a, b, c in base + faces:
            cells.extend([[a, b, c, c+12], [a, b, b+12, c+12], [a, a+12, b+12, c+12]])

    def controls(edges):
        y = points[edges].mean(axis=1)
        on_sphere = ((edges >= 1) & (edges <= 12)).all(axis=1)
        y[on_sphere] = 15 * unit(y[on_sphere])
        return y

    return points, cells, len(magnetic), controls


def _shell(*, refined=False):
    # Explicit air on both sides, a 30 nm wall and a 60 nm axial length.
    def cartesian(q):
        r, theta, z = q.T
        return np.c_[r * np.cos(theta), r * np.sin(theta), z]

    axes = ([65., 125., 155., 220.], np.deg2rad([-45, -22.5, -7.5, 7.5, 22.5, 45]),
            [-94., -30., 30., 94.])
    if refined:
        # Keep the exterior and metal surfaces, change only the subdivisions.
        axes = ([65., 125., 140., 155., 220.],
                np.deg2rad([-45., -22.5, -11.25, 0., 11.25, 22.5, 45.]),
                [-94., -30., -15., 0., 15., 30., 94.])
    q = np.array(list(product(*axes)))
    lengths = tuple(map(len, axes))
    magnetic, air = [], []
    for start in product(*(range(n - 1) for n in lengths)):
        for perm in permutations(range(3)):
            shift = np.vstack((np.zeros((1, 3), int), np.eye(3, dtype=int)[list(perm)].cumsum(0)))
            tet = np.ravel_multi_index((start + shift).T, lengths)
            metal = all(0 < i < n-2 for i, n in zip(start, lengths))
            (magnetic if metal else air).append(tet)
    return (cartesian(q), magnetic + air, len(magnetic),
            lambda edges: cartesian(q[edges].mean(axis=1)))


def grid(case):
    points, cells, count, controls = {"ball": _ball, "shell": _shell, "refined": lambda: _shell(refined=True)}[case]()
    cells = np.array(cells)
    neg = np.linalg.det(points[cells[:, 1:]] - points[cells[:, 0, None]]) < 0
    cells[neg] = cells[neg][:, [0, 2, 1, 3]]
    edges, inverse = np.unique(
        np.sort(cells[:, ij], axis=-1).reshape(-1, 2), axis=0, return_inverse=True,
    )
    t = np.c_[cells, inverse.reshape(-1, 6) + len(points)]
    x = np.vstack((points, controls(edges))) * 1e-9
    return x, t, count, edges


def surfaces(t, nt):
    key = np.array([[1, 2, 3], [0, 3, 2], [0, 1, 3], [0, 2, 1]])

    def boundary(rows):
        faces = rows[:, key].reshape(-1, 3)
        _, first, count = np.unique(
            np.sort(faces, axis=1), axis=0, return_index=True, return_counts=True,
        )
        if count.max() != 2:
            raise ValueError("Nonconforming fixture connectivity")
        return faces[first[count == 1]]

    return boundary(t), boundary(t[:nt])


def _sample(n, order):
    z, weights = np.polynomial.legendre.leggauss(n)
    a, b, c = np.array(list(product((z + 1) / 2, repeat=3))).T
    wt = np.prod(np.array(list(product(weights / 2, repeat=3))), axis=1) * (1-a)**2 * (1-b)
    lam = np.c_[(1-a)*(1-b)*(1-c), a, (1-a)*b, (1-a)*(1-b)*c]
    # Lagrange geometry and potential, Bernstein magnetization.
    i, j = ij.T
    d = lam[:, i, None] * g[j] + lam[:, j, None] * g[i]
    dl = np.concatenate(((4*lam-1)[:, :, None] * g, 4*d), axis=1)
    if order == 1:
        return wt, dl, lam, np.broadcast_to(g, (len(wt), 4, 3))
    if order != 2:
        raise ValueError("Expected P1 or P2")
    basis = np.c_[lam*lam, 2*lam[:, i]*lam[:, j]]
    return wt, dl, basis, np.concatenate((2*lam[:, :, None] * g, 2*d), axis=1)


def _matrix(blocks, rows, cols, shape):
    a, b = blocks.shape[1:]
    indices = np.repeat(rows, b, axis=1).ravel(), np.tile(cols, (1, a)).ravel()
    return coo_matrix((blocks.ravel(), indices), shape=shape).tocsc()


def volume_by_faces(x, t, nt):
    """Apply the divergence theorem on curved magnetic surface triangles."""
    _, faces = surfaces(t, nt)
    pairs = {tuple(pair): k for row in t[:nt] for pair, k in zip(np.sort(row[ij], axis=1), row[4:])}
    x0 = x[t[0, 0]]
    r, v = np.polynomial.legendre.leggauss(5)
    a, b = np.array(list(product((r+1)/2, repeat=2))).T
    wt = np.prod(np.array(list(product(v/2, repeat=2))), axis=1) * (1-a)
    lam = np.c_[(1-a)*(1-b), a, (1-a)*b]
    edge = np.array([[0, 1], [0, 2], [1, 2]])
    i, j = edge.T
    basis = np.c_[lam*(2*lam-1), 4*lam[:, i]*lam[:, j]]
    h = np.vstack((-np.ones(2), np.eye(2)))
    dn = np.concatenate(((4*lam-1)[:, :, None]*h,
                         4*(lam[:, i, None]*h[j] + lam[:, j, None]*h[i])), axis=1)
    result = 0.
    for face in faces:
        y = x[np.r_[face, [pairs[tuple(sorted(pair))] for pair in face[edge]]]] - x0
        tangent = dn.transpose(0, 2, 1) @ y
        result += wt @ np.sum((basis @ y) * np.cross(tangent[:, 0], tangent[:, 1]), axis=1) / 3
    return result


def integrate(case, order, n, flatK=False, flatG=False, custom=None):
    """Return lumped volumes, active dofs, internal operator, demag, Poisson and coupling."""
    x, t, nt, edges = custom or grid(case)
    f, _ = surfaces(t, nt)
    outside = {tuple(sorted(q)) for tri in f for q in combinations(tri, 2)}
    control = {tuple(q): k + len(x) - len(edges) for k, q in enumerate(edges)}
    fixed = np.r_[np.unique(f), [control[q] for q in outside]]
    free = np.setdiff1d(np.arange(len(x)), fixed)
    nodes = t[:nt, :(4 if order == 1 else 10)]
    active, indices = np.unique(nodes, return_inverse=True)
    if np.intersect1d(fixed, active).size:
        raise ValueError("No air between a magnetic dof and the outer boundary")
    indices = indices.reshape(nodes.shape)
    k = len(active)
    wt, dl, basis, db = _sample(n, order)
    straight = x.copy()
    straight[-len(edges):] = x[edges].mean(axis=1)

    def geometry(points):
        jac = dl.transpose(0, 2, 1) @ (points - points[:1])
        det = np.linalg.det(jac)
        if not np.all(det > 0):
            raise ValueError("Invalid element in independent quadrature")
        return np.linalg.inv(jac).transpose(0, 2, 1), det * wt

    poisson, exchange, coupling = [], [], []
    v = np.zeros(k)
    for it, row in enumerate(t):
        inv, dv = geometry((straight if flatK else x)[row])
        grad = dl @ inv
        poisson.append(np.einsum("qia,qja,q->ij", grad, grad, dv, optimize=True))
        if it >= nt:
            continue
        if flatK != flatG:
            inv, dv = geometry((straight if flatG else x)[row])
            grad = dl @ inv
        mgrad = db @ inv
        exchange.append(np.einsum("qia,qja,q->ij", mgrad, mgrad, dv, optimize=True))
        block = np.einsum("qia,qj,q->ija", grad, basis, dv, optimize=True)
        coupling.append(block.reshape(10, -1))
        v[indices[it]] += dv @ basis
    if not np.all(v > 0):
        raise ValueError("Nonpositive magnetic mass")
    phi = _matrix(np.array(poisson), t, t, (len(x), len(x)))[free, :][:, free].tocsc()
    stiffness = _matrix(np.array(exchange), indices, indices, (k, k)).toarray()
    ids = (3 * indices[:, :, None] + np.arange(3)).reshape(nt, -1)
    source = _matrix(np.array(coupling), t[:nt], ids, (len(x), k*3))[free, :].toarray()
    demag = mu * Ms * source.T @ splu(phi).solve(source)
    if not norm(demag - demag.T) < 1e-12 * norm(demag):
        raise ValueError("Asymmetric demag action")
    exchange_matrix = np.kron((2*A/Ms) * stiffness, np.eye(3))
    total = (demag + exchange_matrix) / np.repeat(v, 3)[:, None]
    return v, active, total, demag, phi, source


def B0(case):
    a = {"ball": 0., "shell": np.pi / 4, "refined": np.pi / 4}[case]
    return amp * np.array([np.cos(a), np.sin(a), 0.])


def tangent(m):
    axis = np.eye(3)[np.argmin(np.abs(m), axis=1)]
    first = unit(axis - m * np.sum(axis*m, axis=1)[:, None])
    frame = np.stack((first, np.cross(m, first)), axis=2)
    return np.einsum("ijk,il->ijlk", frame, np.eye(len(m))).reshape(3*len(m), -1)


def field(D, m, h):
    return h - (D @ m.ravel()).reshape(-1, 3)


def RF(D, m, h, v, finite=False):
    """Cartesian complex delta m per 1 mT drive along z, with exp(+i omega t)."""
    U = tangent(m)
    J = np.kron(np.eye(len(m)), np.array([[0., -1.], [1., 0.]]))
    longitudinal = np.sum(m * field(D, m, h), axis=1)
    K = gamma * J @ (U.T @ D @ U + np.diag(np.repeat(longitudinal, 2)))
    f = np.array([0., 0., 1e-3])
    rhs = -gamma * J @ U.T @ np.tile(f, len(m))
    mass = 1j*w * (np.eye(len(J)) - alpha*J)
    mat = mass - K
    y = solve(mat, rhs)
    z = (U @ y).reshape(-1, 3)
    residual = mat @ y - rhs
    wt = np.sqrt(np.repeat(v, 2))
    diagnostics = {
        "true_residual": float(norm(residual) / norm(rhs)),
        "weighted_residual": float(norm(wt*residual) / norm(wt*rhs)),
    }
    if not all(r < 1e-10 for r in diagnostics.values()):
        raise ValueError("Unresolved direct system")
    if finite:
        def rhs_llg(direction, bias):
            return -gamma * (U.T @ np.cross(direction, field(D, direction, bias)).ravel())

        def column(d):
            step = 1e-5
            plus, minus = unit(m + step*d), unit(m - step*d)
            return (rhs_llg(plus, h) - rhs_llg(minus, h)) / (2*step)

        numerical = np.stack([column(vec.reshape(-1, 3)) for vec in U.T], axis=1)
        gain = (rhs_llg(m, h + f) - rhs_llg(m, h - f)) / 2
        y_fd = solve(mass - numerical, gain)
        diagnostics["torque_derivative_relative"] = float(norm(K-numerical) / norm(K))
        diagnostics["solution_from_independent_derivative"] = float(norm(y-y_fd) / norm(y))
        if not diagnostics["solution_from_independent_derivative"] < 1e-4:
            raise ValueError("RF and finite differences disagree")
    return z, diagnostics


def energy(data, m):
    """Magnetostatic energy in J from the independent Dirichlet solution."""
    _, _, _, demag, phi, source = data
    potential = splu(phi).solve(Ms * source @ m.ravel())
    value = 0.5 * mu * potential @ (phi @ potential)
    if not abs(value - 0.5*Ms * (m.ravel() @ demag @ m.ravel())) < value * 1e-12:
        raise ValueError("Poisson energy and magnetic work disagree")
    return float(value)
