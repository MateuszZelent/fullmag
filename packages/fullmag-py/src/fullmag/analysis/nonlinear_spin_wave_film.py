"""Effective field of a travelling spin wave in an open, layered film."""

from __future__ import annotations

from functools import lru_cache

import numpy as np
from numpy.typing import ArrayLike, NDArray

MU0 = 4e-7 * np.pi


def _layer_parameter(
    value: ArrayLike, count: int, name: str, *, positive: bool = False,
) -> NDArray[np.float64]:
    result = np.array(value, dtype=float, copy=True)
    if result.ndim == 0:
        result = np.full(count, result.item())
    if result.shape != (count,) or not np.isfinite(result).all():
        raise ValueError(f"{name} must be finite and scalar or per layer")
    if positive and np.any(result <= 0):
        raise ValueError(f"{name} must be strictly positive")
    return result


def _diagonal_demag(kthickness: NDArray[np.float64]) -> NDArray[np.float64]:
    """Evaluate the mean longitudinal film factor with its small-k limit."""
    x = kthickness
    result = np.zeros_like(x)
    small = x <= 1e-3
    # 1 - (1 - exp(-x))/x has severe cancellation as x approaches zero.
    a = x[small]
    result[small] = a * (0.5 + a * (-1/6 + a * (1/24 + a * (-1/120 + a/720))))
    a = x[~small]
    result[~small] = 1 + np.expm1(-a) / a
    return result


class LayeredFilmField:
    """Full effective field on the uniformly sampled phase of a travelling wave.

    `z_intervals_m` gives the ordered, non-overlapping intervals of magnetic
    cells. A positive gap models a nonmagnetic spacer. The plane of the film
    is (x,y), with phase omega*t - kx*x - ky*y. Demagnetization is evaluated
    in open space using the exact cell-averaged Green function for each h*k.
    """

    def __init__(
        self,
        z_intervals_m: ArrayLike,
        ms_a_per_m: ArrayLike,
        *,
        k_rad_per_m: ArrayLike = (0.0, 0.0),
        bias_a_per_m: ArrayLike = (0.0, 0.0, 0.0),
        exchange_j_per_m: ArrayLike = 0.0,
        d_ind_j_per_m2: ArrayLike = 0.0,
        include_demag: bool = True,
    ) -> None:
        z = np.asarray(z_intervals_m, dtype=float)
        if z.ndim != 2 or z.shape[1] != 2 or len(z) == 0 or not np.isfinite(z).all():
            raise ValueError("z_intervals_m must contain finite lower and upper cell boundaries")
        self._width = z[:, 1] - z[:, 0]
        if np.any(self._width <= 0) or np.any(z[1:, 0] < z[:-1, 1]):
            raise ValueError("z_intervals_m must contain positive ordered non-overlapping cells")
        self._ms = _layer_parameter(ms_a_per_m, len(z), "ms_a_per_m", positive=True)
        self._exchange = _layer_parameter(exchange_j_per_m, len(z), "exchange_j_per_m")
        if np.any(self._exchange < 0):
            raise ValueError("exchange_j_per_m cannot be negative")
        dmi = _layer_parameter(d_ind_j_per_m2, len(z), "d_ind_j_per_m2")
        self._dmi = 2 * dmi / (MU0 * self._ms)
        self._k = np.array(k_rad_per_m, dtype=float, copy=True)
        if self._k.shape != (2,) or not np.isfinite(self._k).all():
            raise ValueError("k_rad_per_m must contain two finite in-plane components")
        self._k_norm = float(np.hypot(*self._k))
        self._longitudinal = self._k / self._k_norm if self._k_norm else np.zeros(2)
        self._bias = np.array(bias_a_per_m, dtype=float, copy=True)
        if self._bias.shape == (3,):
            self._bias = np.broadcast_to(self._bias, (len(z), 3))
        if self._bias.shape != (len(z), 3) or not np.isfinite(self._bias).all():
            raise ValueError("bias_a_per_m must be a uniform or per-layer finite vector")
        if type(include_demag) is not bool:
            raise ValueError("include_demag must be boolean")
        self._include_demag = include_demag
        self._exchange_factor = 2 / (MU0 * self._ms)
        self._gap = np.maximum(0, np.maximum(
            z[:, None, 0] - z[None, :, 1], z[None, :, 0] - z[:, None, 1],
        ))
        ids = np.arange(len(z))
        self._layer_sign = np.sign(ids[:, None] - ids[None, :])
        connected = (z[1:, 0] == z[:-1, 1]) & (self._exchange[:-1] > 0) & (self._exchange[1:] > 0)
        self._face_exchange = np.zeros(len(z) - 1)
        self._face_exchange[connected] = 2 / (
            self._width[:-1][connected] / self._exchange[:-1][connected]
            + self._width[1:][connected] / self._exchange[1:][connected]
        )
        self._demag_kernel = lru_cache(maxsize=3)(self._make_demag_kernel)

    def spin_action_j_s(self, cell_area_m2: float, gamma0_m_per_a_s: float) -> NDArray[np.float64]:
        """Return the spin weight of each cell for a common in-plane area."""
        if not np.isfinite(cell_area_m2) or cell_area_m2 <= 0:
            raise ValueError("cell_area_m2 must be positive and finite")
        if not np.isfinite(gamma0_m_per_a_s) or gamma0_m_per_a_s <= 0:
            raise ValueError("gamma0_m_per_a_s must be positive and finite")
        return (MU0 * cell_area_m2 / gamma0_m_per_a_s) * self._ms * self._width

    def _make_demag_kernel(self, half_size: int) -> NDArray[np.float64]:
        q = self._k_norm * np.arange(half_size)
        x = q[:, None] * self._width
        cell_factor = -np.expm1(-x)
        mean_factor = np.divide(cell_factor, x, out=np.ones_like(x), where=x > 0)
        kernel = 0.5 * mean_factor[:, :, None] * cell_factor[:, None, :]
        kernel *= np.exp(-q[:, None, None] * self._gap)
        i = np.arange(len(self._width))
        kernel[:, i, i] = _diagonal_demag(x)
        return kernel

    def __call__(self, m: NDArray[np.float64], phase: NDArray[np.float64]) -> NDArray[np.float64]:
        """Map magnetization on one uniform phase grid to the field in A/m."""
        m = np.asarray(m, dtype=float)
        phase = np.asarray(phase, dtype=float)
        if phase.ndim != 1 or len(phase) < 3 or m.shape != (len(phase), len(self._width), 3):
            raise ValueError("expected a uniform phase grid and (phase, layer, 3) magnetization")
        if not np.isfinite(phase).all() or not np.allclose(
            np.diff(phase), 2 * np.pi / len(phase), rtol=1e-10, atol=1e-14,
        ):
            raise ValueError("phase must be uniformly spaced over exactly one period")
        if not np.isfinite(m).all():
            raise ValueError("magnetization values must be finite")

        field = np.broadcast_to(self._bias, m.shape).copy()
        flux = self._face_exchange[:, None] * np.diff(m, axis=1)
        finite_volume_scale = (self._exchange_factor / self._width)[:, None]
        field[:, :-1] += finite_volume_scale[:-1] * flux
        field[:, 1:] -= finite_volume_scale[1:] * flux

        if self._k_norm == 0:
            if self._include_demag:
                field[..., 2] -= self._ms * m[..., 2]
            return field

        spectrum = np.fft.rfft(m, axis=0)
        h = np.arange(len(spectrum), dtype=float)
        k_squared = (h * self._k_norm)**2
        response = -k_squared[:, None, None] * (self._exchange_factor * self._exchange)[:, None] * spectrum

        # The in-plane DMI derivative is odd. The Nyquist cosine on an even
        # grid has no recoverable sine partner on the same grid.
        h_odd = h.copy()
        if len(phase) % 2 == 0:
            h_odd[-1] = 0
        gradient = -1j * h_odd[:, None, None] * self._k
        response[..., :2] += self._dmi[None, :, None] * gradient * spectrum[..., 2, None]
        response[..., 2] -= self._dmi * np.sum(gradient * spectrum[..., :2], axis=-1)

        if self._include_demag:
            kernel = self._demag_kernel(len(spectrum))
            skew = kernel * self._layer_sign
            if len(phase) % 2 == 0:
                skew[-1] = 0
            longitudinal = (spectrum[..., :2] @ self._longitudinal) * self._ms
            normal = spectrum[..., 2] * self._ms
            field_l = np.einsum("hts,hs->ht", -kernel, longitudinal)
            field_l += 1j * np.einsum("hts,hs->ht", skew, normal)
            field_z = np.einsum("hts,hs->ht", kernel, normal) - normal
            field_z += 1j * np.einsum("hts,hs->ht", skew, longitudinal)
            response[..., :2] += field_l[..., None] * self._longitudinal
            response[..., 2] += field_z

        return field + np.fft.irfft(response, n=len(phase), axis=0)
