"""Local regularity of quadratic Lagrange geometry, independent of field order."""

from __future__ import annotations

from dataclasses import dataclass
from itertools import combinations, product

import numpy as np
from numpy.typing import NDArray

_EDGES = np.array(list(combinations(range(4), 2))).T
_CHUNK = 4096
_ROUNDOFF = 128 * np.finfo(np.float64).eps


def _polarization() -> NDArray[np.float64]:
    """Average ordered triples with the same cubic barycentric monomial."""
    triples = np.array(list(product(range(4), repeat=3)))
    _, index, count = np.unique(
        np.sort(triples, axis=1), axis=0, return_inverse=True, return_counts=True
    )
    weights = np.zeros((64, 20))
    weights[np.arange(64), index.ravel()] = 1.0 / count[index.ravel()]
    return weights


_POLARIZATION = _polarization()


@dataclass(frozen=True, slots=True)
class Tet10Quality:
    """Dimensionless ratios to the affine determinant and signed volumes in SI."""

    lower_bound: NDArray[np.float64]
    minimum_corner: NDArray[np.float64]
    roundoff_margin: NDArray[np.float64]
    volume_m3: NDArray[np.float64]
    minimum_det_j_m3: float

    @property
    def positive(self) -> NDArray[np.bool_]:
        """False includes inconclusive bounds. It does not prove inversion."""
        return self.lower_bound > self.roundoff_margin


def tet10_quality(nodes_m: NDArray[np.float64]) -> Tet10Quality:
    """Bound det J over each entire cell in local order 0..3, 01, 02, 03, 12, 13, 23.

    Positive corner orientation is required. The margin is a floating-point
    safeguard, not an interval proof. This check is local to each element.
    """
    if np.iscomplexobj(nodes_m):
        raise ValueError("Tet10 geometry requires real positions")
    nodes = np.asarray(nodes_m, dtype=np.float64)
    if nodes.ndim != 3 or nodes.shape[1:] != (10, 3) or not len(nodes):
        raise ValueError("Expected a nonempty array of Tet10 positions (n, 10, 3) in metres")
    values = np.empty((4, len(nodes)))
    minimum_det_j = float("inf")
    i, j = _EDGES
    for start in range(0, len(nodes), _CHUNK):
        batch = nodes[start:start + _CHUNK]
        if not np.isfinite(batch).all():
            raise ValueError("Tet10 geometry requires finite positions in metres")
        with np.errstate(over="ignore", invalid="ignore", divide="ignore"):
            x = batch - batch[:, :1]
            affine = x[:, 1:4]
            reference = np.einsum(
                "ij,ij->i", np.cross(affine[:, 0], affine[:, 1]), affine[:, 2]
            )
            scale = np.linalg.norm(affine, axis=2).prod(axis=1)
            bad = (
                ~np.isfinite(reference) | ~np.isfinite(scale)
                | (reference < np.finfo(np.float64).tiny)
                | (reference <= _ROUNDOFF * scale)
            )
            if np.any(bad):
                index = start + int(np.flatnonzero(bad)[0])
                raise ValueError(
                    f"Tet10 requires positive nonsingular affine orientation at cell {index}"
                )

            # J at corner k consists of the affine rows plus 4(delta_ki - delta_k0).
            offsets = np.zeros((len(batch), 4, 4, 3))
            offsets[:, i, j] = offsets[:, j, i] = 4 * x[:, 4:] - 2 * (x[:, i] + x[:, j])
            jac = affine[:, None] + offsets[:, :, 1:] - offsets[:, :, :1]
            # Multilinearity of det gives all 64 ordered row triples. Polarization
            # groups them into the 20 Bernstein coefficients without a fitted inverse.
            cross = np.cross(jac[:, :, None, 0], jac[:, None, :, 1])
            triples = np.einsum("nijd,nkd->nijk", cross, jac[:, :, 2])
            coeff = triples.reshape(len(batch), 64) @ _POLARIZATION
            corners = np.arange(4)
            corner_min = triples[:, corners, corners, corners].min(axis=1)
            row_bound = np.linalg.norm(jac, axis=3).max(axis=1)
            margin = _ROUNDOFF * (row_bound.prod(axis=1) / reference)
            result = values[:, start:start + len(batch)]
            result[0] = coeff.min(axis=1) / reference
            result[1] = corner_min / reference
            result[2] = margin
            result[3] = coeff.mean(axis=1) / 6
            # Reduce while the affine determinant is available. The minimum
            # relative bound need not occur on the smallest physical cell.
            minimum_det_j = min(minimum_det_j, float(np.min((result[0] - margin) * reference)))
        if not np.isfinite(result).all():
            raise ValueError("Tet10 determinant outside finite FP64 range")
    return Tet10Quality(*values, minimum_det_j_m3=minimum_det_j)
