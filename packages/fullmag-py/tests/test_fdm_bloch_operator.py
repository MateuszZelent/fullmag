"""Independent image sums and Cartesian LL checks of the masked Bloch operator."""

from functools import lru_cache
from importlib.util import find_spec
from itertools import product
from pathlib import Path
import runpy
import unittest

import numpy as np

if find_spec("scipy") is None or find_spec("threadpoolctl") is None:
    raise unittest.SkipTest("The FDM Bloch analysis requires SciPy and threadpoolctl")

from fullmag.analysis.fdm_bloch.kernel import BlochTensor
from fullmag.analysis.fdm_bloch.operator import BlochOperator, exchange_matrix, solve_modes


STEP, MS, AEX, GAMMA = 5e-9, 8e5, 13e-12, 2.211e5
MU0 = 4e-7 * np.pi
G = (0.0, 0.0)
K = (0.31 / STEP, -0.39 / STEP)
ORACLE = Path(__file__).resolve().parents[3] / "scripts/verify_fdm_multilayer_independent_oracle.py"
newell = runpy.run_path(str(ORACLE))["independent_newell_tensor"]


@lru_cache(maxsize=None)
def cell_tensor(x, y, z):
    # The tensor is dimensionless. Measure all lengths in cell widths.
    return np.array(newell((1.,) * 3, (1.,) * 3, (int(x), int(y), int(z))))


def images(lag, period):
    # Average the two distinct image sums at an exact half-period tie.
    centers = [d for d in range(-(period // 2), period // 2 + 1) if (d - lag) % period == 0]
    return [(d + offset, 1 / len(centers)) for d in centers for offset in (-period, 0, period)]


def direct_lag(nx, ny, dx, dy, dz, k):
    return sum(
        wx * wy * cell_tensor(x, y, dz) * np.exp(1j * STEP * (k[0] * x + k[1] * y))
        for (x, wx), (y, wy) in product(images(dx, nx), images(dy, ny))
    )


def direct_exchange(mask, k):
    _, ny, nx = mask.shape
    ids = {tuple(cell): i for i, cell in enumerate(np.argwhere(mask))}
    result = np.zeros((len(ids), len(ids)), complex)
    for (z, y, x), i in ids.items():
        for axis, wave in enumerate((*k, 0.0)):
            for sign in (-1, 1):
                neighbor = [x, y, z]
                neighbor[axis] += sign
                xx, yy, zz = neighbor
                j = ids.get((zz, yy % ny, xx % nx))
                if j is not None:
                    result[i, j] += np.exp(-1j * STEP * sign * wave)
                    result[i, i] -= 1
    return result * (2 * AEX / (MS * STEP**2))


class MaskedBlochChecks(unittest.TestCase):
    def test_signed_lags_and_nyquist_ties(self):
        for nx, ny in ((6, 4), (5, 3)):
            with self.subTest(nx=nx, ny=ny):
                tensor = BlochTensor((2, ny, nx), STEP, (1, 1), [G, K, (-K[0], -K[1])])
                zero, plus, minus = (
                    np.fft.ifftn(tensor.symbol(i), axes=(1, 2, 3)) for i in range(3)
                )
                np.testing.assert_allclose(minus, plus.conj(), atol=2e-11)
                for x, y, z in ((0, 0, 0), (1, -1, 1), (-1, 0, -1),
                                (nx // 2, 1, 1), (nx // 2, ny // 2, -1)):
                    for kernel, k in ((zero, G), (plus, K)):
                        np.testing.assert_allclose(
                            kernel[:, z, y, x], direct_lag(nx, ny, x, y, z, k),
                            rtol=1e-9, atol=2e-11,
                        )

    def test_exchange_wrap_hole_and_open_z(self):
        mask = np.ones((3, 4, 5), bool)
        mask[:, 1, 0] = False
        for k in (G, K):
            actual = exchange_matrix(mask, STEP, MS, AEX, k).toarray()
            np.testing.assert_allclose(actual, direct_exchange(mask, k), atol=1e-13)
            np.testing.assert_allclose(actual, actual.conj().T, atol=1e-13)

    def test_iterative_nonzero_k_with_an_internal_boundary(self):
        # 142 degrees of freedom put this example above the dense cutoff.
        mask = np.ones((1, 8, 9), bool)
        mask[:, 2, 4] = False
        m0 = np.zeros((*mask.shape, 3))
        m0[..., 2] = mask
        tensor = BlochTensor(mask.shape, STEP, (1, 1), [G, K])
        op = BlochOperator(m0, mask, STEP, (0., 0., 2.), MS, AEX, tensor)
        op.at(1)
        frequencies, _, residuals = solve_modes(op, GAMMA, 4)
        matrix = op.rotate(op.K @ np.eye(2 * op.n))
        roots = np.linalg.eigvals(matrix).imag
        expected = np.sort(roots[roots > 0])[:4] * GAMMA / (2 * np.pi * MU0)
        np.testing.assert_allclose(frequencies, expected, rtol=1e-8)
        self.assertLessEqual(np.max(residuals), 1e-7)

    def test_nonzero_k_against_dense_cartesian_ll(self):
        # A perpendicular bias makes +z stationary in a single patterned layer.
        mask = np.ones((1, 4, 5), bool)
        mask[0, 1, 2] = False
        m0 = np.zeros((*mask.shape, 3))
        m0[..., 2] = mask
        tensor = BlochTensor(mask.shape, STEP, (1, 1), [G, K])
        op = BlochOperator(m0, mask, STEP, (0., 0., 2.), MS, AEX, tensor)
        op.at(1)
        frequencies, envelopes, residuals = solve_modes(op, GAMMA, 3)

        _, ny, nx = mask.shape
        cells = np.argwhere(mask[0])

        def demag(k):
            return np.array([
                [direct_lag(nx, ny, x - xx, y - yy, 0, k) for yy, xx in cells]
                for y, x in cells
            ]) * (MU0 * MS)

        # Only the longitudinal static field is evaluated at Gamma.
        static = 2.0 - demag(G)[:, :, 2].sum(axis=1)
        diagonal = np.diag(static) - direct_exchange(mask, K)
        dynamic = demag(K)
        xx, yy, xy = (dynamic[:, :, i] for i in (0, 1, 3))
        ll = np.block([[-xy, -diagonal - yy], [diagonal + xx, xy]])
        roots = np.linalg.eigvals(ll).imag
        expected = np.sort(roots[roots > 0])[:3] * GAMMA / (2 * np.pi * MU0)
        np.testing.assert_allclose(frequencies, expected, rtol=1e-8)
        self.assertLessEqual(np.max(residuals), 1e-7)
        self.assertEqual(envelopes.shape, (3, len(cells), 3))
        np.testing.assert_allclose(envelopes[..., 2], 0, atol=1e-10)
        for frequency, envelope in zip(frequencies, envelopes):
            u = envelope[:, :2].T.ravel()
            b = 2 * np.pi * MU0 * frequency / GAMMA
            self.assertAlmostEqual(np.linalg.norm(u), 1.0, places=9)
            self.assertLessEqual(np.linalg.norm(ll @ u - 1j * b * u) / b, 1e-7)


if __name__ == "__main__":
    unittest.main()
