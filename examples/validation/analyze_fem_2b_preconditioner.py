"""Independent CPU GMRES study on the nonuniform 13.9 GHz RF orbit.

Only the spatial P1/P2 field and frozen 2N by 2N blocks are dense.
No assembled harmonic Jacobian, Floquet data or native derivative is used in
the product. This measures conditioning, not execution on the GPU.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path

import numpy as np
from scipy.linalg import lu_factor, lu_solve
from scipy.sparse.linalg import LinearOperator

if __package__:
    from . import _fem_forced_2b_monodromy as ref
    from ._fem_newton_probe import solve_probe
    from .check_fem_forced_2b_bloch_demag import _source_orbit_identity, check_bloch_demag
else:
    import _fem_forced_2b_monodromy as ref
    from _fem_newton_probe import solve_probe
    from check_fem_forced_2b_bloch_demag import _source_orbit_identity, check_bloch_demag


def _basis(n, k):
    t = 2 * np.pi * np.arange(n) / n
    phases = t[:, None] * np.arange(1, k + 1)
    pairs = np.stack((np.cos(phases), np.sin(phases)), axis=2).reshape(n, -1)
    basis = np.column_stack((np.ones(n), np.sqrt(2) * pairs))
    derivative = np.zeros_like(basis)
    derivative[:, 1::2] = -np.arange(1, k + 1) * basis[:, 2::2]
    derivative[:, 2::2] = np.arange(1, k + 1) * basis[:, 1::2]
    return t, basis, derivative


def _mul(a, b):
    return (a @ b[..., None])[..., 0]


class DrivenProduct:
    """Fixed-pump-frequency directional derivative in a north Lambert chart."""

    def __init__(self, m, exchange, demag, k):
        samples, self.nodes, components = m.shape
        self.k = k
        self.width = 2 * self.nodes
        self.n = self.width * (2 * k + 1)
        if (
            components != 3
            or k < 1
            or samples < 2 * k + 1
            or not np.all(m[..., 2] > 0)
            or not np.allclose(np.linalg.norm(m, axis=2), 1.0, atol=1e-10, rtol=0)
        ):
            raise ValueError("expected resolved unit vectors in the north hemisphere")
        if exchange.shape != (3 * self.nodes,) * 2 or demag.shape != exchange.shape:
            raise ValueError("field action does not match the orbit")
        self.exchange = exchange
        self.field = exchange + demag
        q = m[..., :2] / np.sqrt((1 + m[..., 2:]) / 2)
        basis = _basis(samples, k)[1]
        self.x = (basis.T @ q.reshape(samples, -1) / samples).ravel()
        self.theta, self.b, self.db = _basis(4 * k + 5, k)

    def _values(self, x, direction=None):
        def synthesize(vector):
            c = vector.reshape(-1, self.width)
            return tuple((b @ c).reshape(len(self.theta), self.nodes, 2) for b in (self.b, self.db))

        def project(r):
            return (self.b.T @ r.reshape(len(self.theta), -1) / len(self.theta)).ravel()

        q, dq = synthesize(x)
        s = np.sqrt(1.0 - 0.25 * np.sum(q * q, axis=-1, keepdims=True))
        m = np.concatenate((s * q, 2 * s * s - 1.0), axis=-1)
        qq = q[..., None] * q[..., None, :]
        dxy = s[..., None] * np.eye(2) - qq / (4 * s[..., None])
        d = np.concatenate((dxy, -q[..., None, :]), axis=-2)
        dt = d.swapaxes(-1, -2)
        velocity = _mul(d, dq)
        h = ref.field(m, self.theta, self.field)
        scale = ref.GAMMA / ref.OMEGA
        r = velocity - ref.ALPHA * np.cross(m, velocity) + scale * np.cross(m, h)
        if direction is None:
            return project(_mul(dt, r))
        u, du = synthesize(direction)
        ds = -np.sum(q * u, axis=-1, keepdims=True) / (4 * s)
        mixed = u[..., None] * q[..., None, :]
        change = ds[..., None] * (np.eye(2) + qq / (4 * s[..., None] ** 2)) - (
            mixed + mixed.swapaxes(-1, -2)
        ) / (4 * s[..., None])
        dd = np.concatenate((change, -u[..., None, :]), axis=-2)
        dm = _mul(d, u)
        dv = _mul(dd, dq) + _mul(d, du)
        dh = (dm.reshape(len(self.theta), -1) @ self.field.T).reshape(dm.shape)
        dr = (
            dv
            - ref.ALPHA * (np.cross(dm, velocity) + np.cross(m, dv))
            + scale * (np.cross(dm, h) + np.cross(m, dh))
        )
        return project(_mul(dt, dr) + _mul(dd.swapaxes(-1, -2), r))

    def apply(self, direction):
        return self._values(self.x, direction)

    def inverse(self, poisson):
        field = self.field if poisson else self.exchange
        xy = np.flatnonzero(np.arange(3 * self.nodes) % 3 != 2)
        hz = np.repeat(0.32 / ref.MU + field[2::3, 2::3].sum(axis=1), 2)
        rotation = np.kron(np.eye(self.nodes), np.array([[0.0, -1.0], [1.0, 0.0]]))
        static = (ref.GAMMA / ref.OMEGA) * rotation @ (field[np.ix_(xy, xy)] - np.diag(hz))
        rate = np.eye(self.width) - ref.ALPHA * rotation
        factors = [lu_factor(static)] + [
            lu_factor(static + 1j * h * rate) for h in range(1, self.k + 1)
        ]

        def solve(x):
            b = x.reshape(-1, self.width)
            v = np.empty_like(b)
            v[0] = lu_solve(factors[0], b[0])
            for h in range(1, self.k + 1):
                y = lu_solve(factors[h], b[2 * h - 1] - 1j * b[2 * h])
                v[2 * h - 1], v[2 * h] = y.real, -y.imag
            return v.ravel()

        return LinearOperator((self.n, self.n), matvec=solve, dtype=float)

    def probe(self, seed):
        rng = np.random.default_rng(seed)
        direction = rng.standard_normal(self.n)
        direction /= np.linalg.norm(direction)
        product = self.apply(direction)
        h = 1.0e-6
        central = (self._values(self.x + h * direction) - self._values(self.x - h * direction)) / (
            2 * h
        )
        error = float(np.linalg.norm(central - product) / np.linalg.norm(product))
        if not error < 1.0e-7:
            raise ValueError(
                "forced Gilbert directional derivative differs from nonlinear difference"
            )
        operator = LinearOperator((self.n, self.n), matvec=self.apply, dtype=float)
        results = solve_probe(
            operator,
            rng.standard_normal(self.n),
            (
                ("none", None),
                ("exchange", self.inverse(False)),
                ("exchange_poisson", self.inverse(True)),
            ),
        )
        return dict(
            harmonics=self.k,
            dimension=self.n,
            directional_error=error,
            gmres=results,
            full_jacobian_bytes=8 * self.n**2,
            frozen_lu_values_bytes=8 * (1 + 2 * self.k) * self.width**2,
        )


def analyze(root: Path, expected_device: str, harmonics=(1, 3, 7)):
    artifact = root / "artifacts/floquet_stability"
    (source,) = (p.parent for p in root.glob("stages/*/nonlinear_frc.zarr"))
    check_bloch_demag(artifact, source, expected_device=expected_device)
    manifest = json.loads((artifact / "manifest.json").read_bytes())
    records = [json.loads(line) for line in (artifact / "spectra.jsonl").read_text().splitlines()]
    mesh, samples = _source_orbit_identity(
        source, manifest, records, expected_backend="fem", expected_device=expected_device
    )
    ops, nodes, _ = ref.build(mesh)
    exchange, demag, _ = ops(0.0)
    return dict(
        method="CPU independent matrix-free 2B tangent",
        run_id=manifest["run_id"],
        relative_tolerance=1.0e-9,
        restart=32,
        max_restarts=5,
        seed=793,
        cases=[
            DrivenProduct(samples[:, nodes], exchange.real, demag.real, k).probe(793)
            for k in harmonics
        ],
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--expected-device", choices=("cpu", "gpu"), default="cpu")
    args = parser.parse_args()
    print(json.dumps(analyze(args.run, args.expected_device), allow_nan=False, indent=2))
