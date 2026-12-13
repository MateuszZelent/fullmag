"""Independent P1 exchange and P2 magnetostatic weak forms for small FEM checks.

Build every element before identifying Bloch nodes. For a finite sample all
exterior triangles fix the potential, including their edge degrees of freedom.
"""

from collections import Counter
import itertools
import math

import numpy as np
from scipy.linalg import solve

MU = 4e-7 * math.pi


def rel(a, b):
    return float(np.linalg.norm(a - b) / max(1e-300, np.linalg.norm(b)))


def assemble(mesh, saturation, exchange_stiffness, *, period=None):
    """Return a field operator for signed sectors, representative nodes, magnetic volumes and sizes."""
    xyz = np.asarray(mesh["nodes"], float)
    tetra = np.array(mesh["cells"]["nodes"]).reshape(-1, 4)
    magnetic = np.asarray(mesh["element_markers"]) == 1
    faces = np.array(mesh["facets"]["nodes"]).reshape(-1, 3)
    outer = faces[np.asarray(mesh["boundary_markers"]) == 99]
    if period is None:
        faces_by_incidence = Counter(
            tuple(sorted(f)) for t in tetra for f in itertools.combinations(t, 3)
        )
        expected = {face for face, count in faces_by_incidence.items() if count == 1}
        if (
            len(outer) != len(expected)
            or {tuple(sorted(face)) for face in outer} != expected
            or mesh.get("periodic_node_pairs")
        ):
            raise ValueError("finite-cell Dirichlet boundary disagrees with exterior triangles")
    edges = list(itertools.combinations(range(4), 2))
    edge_id = {
        e: k + len(xyz)
        for k, e in enumerate(
            sorted(set(tuple(sorted((u[i], u[j]))) for u in tetra for i, j in edges))
        )
    }
    n = len(xyz) + len(edge_id)
    fixed = set(outer.ravel())
    fixed.update(
        edge_id[tuple(sorted(pair))] for f in outer for pair in itertools.combinations(f, 2)
    )
    rep = np.arange(n)
    if period is not None:
        # Identify translated nodes solely from their coordinates. Check that the
        # actual serialized signed-periodic correspondence gives the same seam.
        for i in np.flatnonzero(abs(xyz[:, 0] - period / 2) < 1e-15):
            matches = np.flatnonzero(
                np.linalg.norm(xyz - (xyz[i] - [period, 0, 0]), axis=1) < 1e-15
            )
            if len(matches) != 1:
                raise ValueError("periodic counterpart is not unique")
            rep[i] = matches[0]
        seam = {tuple(sorted((i, rep[i]))) for i in range(len(xyz)) if i != rep[i]}
        if not (
            seam == {tuple(sorted([p["node_a"], p["node_b"]])) for p in mesh["periodic_node_pairs"]}
        ):
            raise ValueError("geometric and saved periodic correspondences differ")
        for (a, b), i in edge_id.items():
            if rep[a] != a and rep[b] != b:
                rep[i] = edge_id[tuple(sorted((rep[a], rep[b])))]
        if not all((i in fixed) == (rep[i] in fixed) for i in range(n)):
            raise ValueError("periodic identification changes a Dirichlet degree of freedom")
    free = sorted(set(rep) - fixed)
    # K, C, G and S are the P2 Laplacian, charge load from P1 spins,
    # weak recovery of the negative gradient and P1 exchange stiffness.
    K = np.zeros((n, n))
    C = np.zeros((n, len(xyz) * 3))
    G = np.zeros((len(xyz) * 3, n))
    S = np.zeros((len(xyz), len(xyz)))
    mass = np.zeros(len(xyz))
    # The four equal-weight barycentric points integrate quadratic products.
    a = (5 - math.sqrt(5)) / 20
    quad = np.eye(4) * (1 - 4 * a) + a
    for t, mag in zip(tetra, magnetic):
        E = xyz[t[1:]] - xyz[t[0]]
        v = abs(np.linalg.det(E)) / 6
        g = np.linalg.inv(E).T
        g = np.vstack([-g.sum(axis=0), g])
        p = list(t) + [edge_id[tuple(sorted((t[i], t[j])))] for i, j in edges]
        if mag:
            S[np.ix_(t, t)] += v * (g @ g.T)
            mass[t] += v / 4
        for w in quad:
            g2 = np.vstack(
                [(4 * w - 1)[:, None] * g, [4 * (w[i] * g[j] + w[j] * g[i]) for i, j in edges]]
            )
            K[np.ix_(p, p)] += 0.25 * v * (g2 @ g2.T)
            if mag:
                vec = (3 * t[:, None] + np.arange(3)[None, :]).ravel()
                C[np.ix_(p, vec)] += (
                    0.25 * v * saturation * (g2[:, None, :] * w[None, :, None]).reshape(10, 12)
                )
                for i, node in enumerate(t):
                    # Gradient recovery directly from the quadrature weights.
                    G[np.ix_(3 * node + np.arange(3), p)] -= 0.25 * v * w[i] * g2.T
    nodes = sorted(set(rep[np.flatnonzero(mass > 0)]))
    sizes = (len(xyz), len(tetra), int(sum(magnetic)), int(sum(mass > 0)), len(nodes), len(free))
    mp = {v: i for i, v in enumerate(nodes)}
    fp = {v: i for i, v in enumerate(free)}
    im = np.flatnonzero(mass > 0)
    ip = np.array([i for i in range(n) if rep[i] in fp])
    mc = np.bincount([mp[rep[i]] for i in im], weights=mass[im])
    weights = np.repeat(mc, 3)

    def operators(q):
        if period is None and q != 0.0:
            raise ValueError("a finite sample has no nonzero Bloch sector")
        # The right face is translated by the period. Test functions acquire
        # the conjugate translation in both weak equations.
        ep = 1.0 if period is None else np.exp(-1j * q * period)
        P = np.zeros((n, len(free)), complex)
        T = np.zeros((len(xyz), len(nodes)), complex)
        T[im, [mp[rep[i]] for i in im]] = np.where(rep[im] == im, 1.0, ep)
        P[ip, [fp[rep[i]] for i in ip]] = np.where(rep[ip] == ip, 1.0, ep)
        T3 = np.kron(T, np.eye(3))
        Kq = P.conj().T @ K @ P
        Cq = P.conj().T @ C @ T3
        phi = solve(Kq, Cq, assume_a="pos")
        dem = (T3.conj().T @ G @ P @ phi) / weights[:, None]
        schur = -Cq.conj().T @ phi / (saturation * weights[:, None])
        ex = (-2 * exchange_stiffness / (MU * saturation)) * np.kron(
            (T.conj().T @ S @ T) / mc[:, None], np.eye(3)
        )
        D = weights[:, None] * dem
        rec = rel(dem, schur)
        herm = rel(D, D.conj().T)
        en = rel(-saturation * D, phi.conj().T @ Kq @ phi)
        err = rel(Kq @ phi, Cq)
        if not (
            max(rec, herm, en, err) < 2e-12
            and np.linalg.eigvalsh(D).max() < 2e-12 * np.linalg.norm(D)
        ):
            raise ValueError("demagnetizing field violates the weak equation or energy identity")
        return ex, dem, dict(field=rec, hermitian=herm, energy=en, poisson=err)

    return operators, np.array(nodes), mc, sizes
