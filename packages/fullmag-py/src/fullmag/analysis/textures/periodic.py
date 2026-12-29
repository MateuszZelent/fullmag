"""Periodic boundary condition (PBC) geometry: orthogonal & oblique Bravais cells, seam unwrapping, and minimum-image shifts."""

from __future__ import annotations

from dataclasses import dataclass
import math
from typing import Sequence

import numpy as np
from numpy.typing import NDArray

from .models import TextureSupportV1


@dataclass(frozen=True)
class PeriodicDisplacementResult:
    """Minimum-image displacement between two wrapped positions on a periodic domain."""

    delta_uv_m: tuple[float, float]
    delta_image_shift: tuple[int, int]
    distance_m: float
    second_best_distance_m: float | None
    is_half_period_ambiguous: bool


class PeriodicDomain2D:
    """2D periodic domain supporting 0, 1, or 2 orthogonal or oblique period vectors."""

    def __init__(
        self,
        *,
        periodic_axes: tuple[bool, bool] = (False, False),
        period_vectors_uv_m: tuple[tuple[float, float] | None, tuple[float, float] | None] = (None, None),
        origin_uv_m: tuple[float, float] = (0.0, 0.0),
    ) -> None:
        self.periodic_axes = (bool(periodic_axes[0]), bool(periodic_axes[1]))
        self.origin_uv_m = (float(origin_uv_m[0]), float(origin_uv_m[1]))

        v0 = (
            np.asarray(period_vectors_uv_m[0], dtype=np.float64)
            if (self.periodic_axes[0] and period_vectors_uv_m[0] is not None)
            else None
        )
        v1 = (
            np.asarray(period_vectors_uv_m[1], dtype=np.float64)
            if (self.periodic_axes[1] and period_vectors_uv_m[1] is not None)
            else None
        )
        if self.periodic_axes[0] and v0 is None:
            raise ValueError("periodic_axes[0] is True but period_vectors_uv_m[0] is None")
        if self.periodic_axes[1] and v1 is None:
            raise ValueError("periodic_axes[1] is True but period_vectors_uv_m[1] is None")

        if v0 is not None:
            if v0.shape != (2,) or not np.all(np.isfinite(v0)) or float(np.linalg.norm(v0)) <= 0.0:
                raise ValueError(f"Invalid first period vector: {period_vectors_uv_m[0]!r}")
        if v1 is not None:
            if v1.shape != (2,) or not np.all(np.isfinite(v1)) or float(np.linalg.norm(v1)) <= 0.0:
                raise ValueError(f"Invalid second period vector: {period_vectors_uv_m[1]!r}")
        if v0 is not None and v1 is not None:
            det = float(v0[0] * v1[1] - v0[1] * v1[0])
            scale = float(np.linalg.norm(v0) * np.linalg.norm(v1))
            if abs(det) <= 1.0e-12 * scale:
                raise ValueError("Two periodic basis vectors must be linearly independent")

        self._v0 = v0
        self._v1 = v1

        # Build 2x2 basis matrix B = [b0 | b1] completing any non-periodic axis orthogonally
        if v0 is not None and v1 is not None:
            self._basis = np.column_stack((v0, v1))
        elif v0 is not None:
            n0 = v0 / float(np.linalg.norm(v0))
            perp = np.array([-n0[1], n0[0]], dtype=np.float64)
            self._basis = np.column_stack((v0, perp))
        elif v1 is not None:
            n1 = v1 / float(np.linalg.norm(v1))
            perp = np.array([n1[1], -n1[0]], dtype=np.float64)
            self._basis = np.column_stack((perp, v1))
        else:
            self._basis = np.eye(2, dtype=np.float64)

        self._inv_basis = np.linalg.inv(self._basis)
        # A reduced basis makes the nearest-image search exact for oblique cells.
        # Columns of the integer transform map reduced shifts to original images.
        reduced = self._basis.copy()
        transform = np.eye(2, dtype=np.int64)
        if all(self.periodic_axes):
            for _ in range(100):
                if float(reduced[:, 1] @ reduced[:, 1]) < float(reduced[:, 0] @ reduced[:, 0]):
                    reduced = reduced[:, [1, 0]]
                    transform = transform[:, [1, 0]]
                mu = int(np.rint(float(reduced[:, 0] @ reduced[:, 1]) /
                                 float(reduced[:, 0] @ reduced[:, 0])))
                if mu == 0:
                    break
                reduced[:, 1] -= mu * reduced[:, 0]
                transform[:, 1] -= mu * transform[:, 0]
            else:
                raise ValueError("Periodic basis reduction did not converge")
        self._image_basis = reduced
        self._image_inverse = np.linalg.inv(reduced)
        self._image_transform = transform

    @classmethod
    def from_support(cls, support: TextureSupportV1) -> "PeriodicDomain2D":
        u0 = float(
            support.origin_m[0] * support.u_axis[0]
            + support.origin_m[1] * support.u_axis[1]
            + support.origin_m[2] * support.u_axis[2]
        )
        v0 = float(
            support.origin_m[0] * support.v_axis[0]
            + support.origin_m[1] * support.v_axis[1]
            + support.origin_m[2] * support.v_axis[2]
        )
        p0, p1 = support.period_vectors_uv_m
        if support.periodic_axes[0] and p0 is None and support.grid_shape_uv and support.cell_size_uv_m:
            p0 = (support.grid_shape_uv[0] * support.cell_size_uv_m[0], 0.0)
        if support.periodic_axes[1] and p1 is None and support.grid_shape_uv and support.cell_size_uv_m:
            p1 = (0.0, support.grid_shape_uv[1] * support.cell_size_uv_m[1])
        return cls(
            periodic_axes=support.periodic_axes,
            period_vectors_uv_m=(p0, p1),
            origin_uv_m=(u0, v0),
        )

    @property
    def is_periodic(self) -> bool:
        return self.periodic_axes[0] or self.periodic_axes[1]

    def shift_to_uv(self, shift: tuple[int, int]) -> tuple[float, float]:
        dx, dy = 0.0, 0.0
        if self._v0 is not None and shift[0] != 0:
            dx += shift[0] * float(self._v0[0])
            dy += shift[0] * float(self._v0[1])
        if self._v1 is not None and shift[1] != 0:
            dx += shift[1] * float(self._v1[0])
            dy += shift[1] * float(self._v1[1])
        return (dx, dy)

    def wrap_point(self, uv_m: Sequence[float]) -> tuple[tuple[float, float], tuple[int, int]]:
        """Wrap ``(u, v)`` into the primary periodic cell and return ``(wrapped_uv, image_shift)``.

        Satisfies ``uv_m == wrapped_uv + shift_to_uv(image_shift)``.
        """
        u, v = float(uv_m[0]), float(uv_m[1])
        if not self.is_periodic:
            return (u, v), (0, 0)

        rel = np.array([u - self.origin_uv_m[0], v - self.origin_uv_m[1]], dtype=np.float64)
        frac = self._inv_basis @ rel
        n0 = int(math.floor(float(frac[0]) + 1.0e-14)) if self.periodic_axes[0] else 0
        n1 = int(math.floor(float(frac[1]) + 1.0e-14)) if self.periodic_axes[1] else 0
        if self.periodic_axes[0]:
            frac[0] -= n0
        if self.periodic_axes[1]:
            frac[1] -= n1
        wrapped = np.array(self.origin_uv_m, dtype=np.float64) + (self._basis @ frac)
        return (float(wrapped[0]), float(wrapped[1])), (n0, n1)

    def unwrap_from_shift(
        self, wrapped_uv_m: Sequence[float], image_shift: tuple[int, int]
    ) -> tuple[float, float]:
        sx, sy = self.shift_to_uv(image_shift)
        return (float(wrapped_uv_m[0]) + sx, float(wrapped_uv_m[1]) + sy)

    def minimum_image_displacement(
        self,
        prev_wrapped_uv_m: Sequence[float],
        curr_wrapped_uv_m: Sequence[float],
        *,
        half_period_rel_tol: float = 1.0e-5,
    ) -> PeriodicDisplacementResult:
        """Compute exact Euclidean minimum-image vector across orthogonal or oblique periodic cells.

        Returns ``delta_uv_m = curr_wrapped + shift_to_uv(delta_shift) - prev_wrapped`` minimizing
        ``||delta_uv_m||_2``, and flags ``is_half_period_ambiguous=True`` when two distinct
        periodic images tie within ``half_period_rel_tol`` (e.g., displacement of exactly L/2).
        """
        raw_dx = float(curr_wrapped_uv_m[0]) - float(prev_wrapped_uv_m[0])
        raw_dy = float(curr_wrapped_uv_m[1]) - float(prev_wrapped_uv_m[1])
        if not self.is_periodic:
            dist = math.hypot(raw_dx, raw_dy)
            return PeriodicDisplacementResult(
                delta_uv_m=(raw_dx, raw_dy),
                delta_image_shift=(0, 0),
                distance_m=dist,
                second_best_distance_m=None,
                is_half_period_ambiguous=False,
            )

        raw_vec = np.array([raw_dx, raw_dy], dtype=np.float64)
        frac = self._image_inverse @ raw_vec
        c0 = -int(round(float(frac[0]))) if self.periodic_axes[0] else 0
        c1 = -int(round(float(frac[1]))) if self.periodic_axes[1] else 0
        range0 = (c0 - 1, c0, c0 + 1) if self.periodic_axes[0] else (0,)
        range1 = (c1 - 1, c1, c1 + 1) if self.periodic_axes[1] else (0,)
        candidates: list[tuple[float, tuple[int, int], tuple[float, float]]] = []
        for s0 in range0:
            for s1 in range1:
                orig = self._image_transform @ np.array([s0, s1], dtype=np.int64)
                shift = (int(orig[0]), int(orig[1]))
                sx, sy = self.shift_to_uv(shift)
                dx, dy = raw_dx + sx, raw_dy + sy
                candidates.append((math.hypot(dx, dy), shift, (dx, dy)))

        candidates.sort(key=lambda item: (item[0], abs(item[1][0]) + abs(item[1][1]), item[1]))
        best_d, best_shift, best_vec = candidates[0]
        second_d = candidates[1][0] if len(candidates) > 1 else None

        # Characteristic shortest period length for relative tie tolerance
        period_norms = [
            float(np.linalg.norm(v))
            for v in (self._v0, self._v1)
            if v is not None
        ]
        min_period = min(period_norms) if period_norms else 1.0
        is_ambiguous = False
        if second_d is not None and best_d > 1.0e-15 * min_period:
            if abs(second_d - best_d) <= half_period_rel_tol * max(second_d, 0.5 * min_period):
                is_ambiguous = True

        return PeriodicDisplacementResult(
            delta_uv_m=best_vec,
            delta_image_shift=best_shift,
            distance_m=best_d,
            second_best_distance_m=second_d,
            is_half_period_ambiguous=is_ambiguous,
        )

    def unwrap_points_around_reference(
        self,
        points_uv_m: NDArray[np.float64],
        reference_uv_m: Sequence[float],
    ) -> NDArray[np.float64]:
        """Unwrap an array of ``(N, 2)`` points to their nearest periodic images around ``reference_uv_m``."""
        pts = np.asarray(points_uv_m, dtype=np.float64)
        if not self.is_periodic or pts.size == 0:
            return pts.copy()

        ref = np.array([float(reference_uv_m[0]), float(reference_uv_m[1])], dtype=np.float64)
        raw_delta = pts - ref[None, :]
        frac = raw_delta @ self._image_inverse.T
        c0 = -np.rint(frac[:, 0]).astype(np.int64) if self.periodic_axes[0] else np.zeros(len(pts), dtype=np.int64)
        c1 = -np.rint(frac[:, 1]).astype(np.int64) if self.periodic_axes[1] else np.zeros(len(pts), dtype=np.int64)
        best_pts = pts.copy()
        best_dist2 = np.full(len(pts), np.inf, dtype=np.float64)
        for d0 in ((-1, 0, 1) if self.periodic_axes[0] else (0,)):
            for d1 in ((-1, 0, 1) if self.periodic_axes[1] else (0,)):
                shifts = np.column_stack((c0 + d0, c1 + d1))
                cand = pts + shifts @ self._image_basis.T
                dist2 = np.sum((cand - ref[None, :]) ** 2, axis=1)
                improved = dist2 < best_dist2
                best_dist2[improved] = dist2[improved]
                best_pts[improved] = cand[improved]
        return best_pts
