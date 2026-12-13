"""Independent CPU conditioning experiment at the axial CPP current minimum.

Use all nodal degrees of freedom in the rotating frame. Only the base state
is stationary in that frame. Perturbations retain all temporal harmonics.
"""

import argparse
import json
from pathlib import Path

import numpy as np
from scipy.linalg import lu_factor, lu_solve
from scipy.sparse.linalg import LinearOperator

if __package__:
    from ._fem_newton_probe import solve_probe
    from .check_fem_autonomous_2c_fold import axial_samples, require
else:
    from _fem_newton_probe import solve_probe
    from check_fem_autonomous_2c_fold import axial_samples, require


def secant(first, second):
    v = np.r_[second[0] - first[0], second[1] - first[1]]
    length = np.linalg.norm(v)
    require(length > 1e-10, "indistinguishable secant anchors")
    return v / length


class RotatingProduct:
    """One real DC block (including phase and secant) and K cosine/sine pairs."""

    def __init__(self, cell, state, tangent, harmonics):
        self.cell = cell
        self.y, self.j = state
        self.d = 2 * cell.n
        self.k = harmonics
        self.tangent = tangent
        n = self.d * (2 * harmonics + 1) + 2
        require(
            harmonics > 0 and tangent.shape == (self.d + 2,),
            "invalid CPP product layout",
        )
        self.operator = LinearOperator((n, n), self.action, dtype=float)

    def dc(self):
        fixed = self.cell.jacobian(self.y, self.j)
        current = self.cell.residual(self.y, 1) - self.cell.residual(self.y, 0)
        return np.vstack([np.column_stack([fixed, current]), self.tangent])

    def action(self, vector):
        # Apply the derivative to all coefficient directions in one pass.
        # Frequency, current and the two constraints only live in the DC block.
        v = vector.ravel()
        d = self.d
        z = np.zeros((2 * self.k + 1, d + 2))
        z[0] = v[: d + 2]
        z[1:, :d] = v[d + 2 :].reshape(-1, d)
        h = 1e-23
        r = self.cell.residual(self.y + 1j * h * z[:, :-1], self.j + 1j * h * z[:, -1:])
        product = r.imag / h
        dc = np.r_[product[0], self.tangent @ z[0]]
        ac = product[1:, :d].reshape(self.k, 2, d)
        rates = self.y[-1] * np.arange(1, self.k + 1)[:, None]
        ac[:, 0] -= rates * z[2::2, :d]
        ac[:, 1] += rates * z[1::2, :d]
        return np.r_[dc, ac.ravel()]

    def inverse(self):
        dc = self.dc()
        steady = lu_factor(dc)
        harmonic = [
            lu_factor(dc[: self.d, : self.d] - 1j * k * self.y[-1] * np.eye(self.d))
            for k in range(1, self.k + 1)
        ]

        def apply(vector):
            v = vector.ravel()
            value = np.empty_like(v, dtype=float)
            value[: self.d + 2] = lu_solve(steady, v[: self.d + 2])
            pairs = v[self.d + 2 :].reshape(self.k, 2, self.d)
            solved = value[self.d + 2 :].reshape(pairs.shape)
            for block, (c, s), pair in zip(harmonic, pairs, solved):
                x = lu_solve(block, c - 1j * s)
                pair[0], pair[1] = x.real, -x.imag
            return value

        stored_bytes = steady[0].nbytes + sum(factor[0].nbytes for factor in harmonic)
        return LinearOperator(self.operator.shape, apply, dtype=float), stored_bytes

    def difference_error(self, vector):
        # Check the spectral products in a separate phase collocation basis.
        angles = (np.arange(8 * self.k + 3) + 0.37) * (2 * np.pi / (8 * self.k + 3))
        rates = np.arange(1, self.k + 1)
        phase = np.outer(angles, rates)
        c, s = np.cos(phase), np.sin(phase)

        def evaluate(v):
            pairs = v[self.d + 2 :].reshape(self.k, 2, self.d)
            a, b = pairs[:, 0], pairs[:, 1]
            return v[: self.d] + c @ a + s @ b, (c * rates) @ b - (s * rates) @ a

        dx, dv = evaluate(vector)
        step = 2e-6 / max(1.0, np.max(np.abs(dx)))

        def residual(eps):
            y = np.tile(self.y, (len(angles), 1))
            y[:, -1] += eps * vector[self.d]
            y[:, :-1] = self.y[:-1] + eps * dx
            f = self.cell.residual(y, self.j + eps * vector[self.d + 1])
            return f[:, :-1] - eps * dv * y[:, -1:]

        direct = (residual(step) - residual(-step)) / (2 * step)
        analytic, _ = evaluate(self.action(vector))
        return float(np.linalg.norm(direct - analytic) / np.linalg.norm(analytic))


def analyze(folder: Path, expected_device: str, harmonics=(3, 7)):
    cell, states, _, hill, _ = axial_samples(folder, expected_device=expected_device)
    lo, hi = hill["crossings"][0]
    old = states[lo - 1]
    left, right = states[lo], states[hi]
    root, _ = cell.correct(left, right)
    cell.certify(root)
    fold = cell.unpack(root)[:2]
    tangent = secant(old, left)
    report = []
    for k in harmonics:
        frozen, stored = RotatingProduct(cell, old, tangent, k).inverse()
        size = frozen.shape[0]
        rhs = np.random.default_rng(20261213).standard_normal(size)
        for label, state in ((str(lo), left), (str(hi), right), ("fold", fold)):
            target = RotatingProduct(cell, state, tangent, k)
            dc = target.dc()
            fixed_min = np.linalg.svd(dc[:-1, :-1], compute_uv=False)[-1]
            palc_min = np.linalg.svd(dc, compute_uv=False)[-1]
            require(
                palc_min > 1e-6 and (label != "fold" or fixed_min < 1e-10),
                "lost fixed-current kernel or singular PALC border",
            )
            error = target.difference_error(rhs)
            require(error < 1e-7, "incorrect rotating-frame Newton action")
            solvers = solve_probe(
                target.operator, rhs, [("none", None), ("frozen", frozen)]
            )
            report.append(
                dict(
                    point=label,
                    harmonics=k,
                    size=size,
                    dense_bytes=8 * size**2,
                    factor_bytes=stored,
                    dc_fixed_min=float(fixed_min),
                    dc_palc_min=float(palc_min),
                    relative_difference=error,
                    solvers=solvers,
                )
            )
    return {
        "coordinates": "rotating_mz_phi",
        "freeze_index": lo - 1,
        "seed": 20261213,
        "restart": 32,
        "max_restarts": 5,
        "relative_tolerance": 1.0e-9,
        "cases": report,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--expected-device", choices=("cpu", "gpu"), default="cpu")
    args = parser.parse_args()
    print(
        json.dumps(
            analyze(args.folder, args.expected_device), indent=2, allow_nan=False
        )
    )
