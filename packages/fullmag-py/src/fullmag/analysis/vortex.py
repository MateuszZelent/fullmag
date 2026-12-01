"""Vortex core position tracking, polarity/chirality diagnostics, and orbit analysis.

Provides tools for extracting the polarity-agnostic vortex core state
``(x_m, y_m, P, C, core_radius_m)`` from spatially resolved magnetization
snapshots and analyzing the resulting orbital dynamics.
"""

from __future__ import annotations

from dataclasses import dataclass
import math

import numpy as np
from numpy.typing import NDArray

DEFAULT_VORTEX_WEIGHT_POWER: float = 4.0
DEFAULT_VORTEX_MIN_ABS_MZ: float = 0.5
DEFAULT_VORTEX_CHIRALITY_INNER_RADIUS_M: float = 15.0e-9


@dataclass(frozen=True)
class VortexCoreStateResult:
    """Canonical 5-field vortex core state plus diagnostic metadata.

    Follows ``docs/physics/1040`` §2.3:

    - ``polarity`` ``P in {+1, -1}``, or ``0`` when expelled (``peak_abs_mz < min_abs_mz``).
    - ``chirality`` ``C in {+1, -1}`` (``+1`` = CCW viewed from ``+z`` = CW viewed
      from bottom ``-z``, aligned with ``+phi_hat`` and ``+I_DC`` Oersted field),
      or ``0`` when expelled or undetermined.
    """

    x_m: float
    y_m: float
    polarity: int
    chirality: int
    core_radius_m: float
    circulation_raw: float
    peak_abs_mz: float
    multi_core_detected: bool = False


def _prepare_1d_sample_arrays(
    mz: NDArray[np.floating],
    x: NDArray[np.floating],
    y: NDArray[np.floating],
    *,
    volumes: NDArray[np.floating] | None = None,
    active_mask: NDArray[np.bool_] | None = None,
) -> tuple[NDArray[np.float64], NDArray[np.float64], NDArray[np.float64], NDArray[np.float64]]:
    mz_arr = np.asarray(mz, dtype=np.float64)
    x_arr = np.asarray(x, dtype=np.float64)
    y_arr = np.asarray(y, dtype=np.float64)

    # Support 3D (Nz, Ny, Nx) magnetization paired with 2D (Ny, Nx) coordinates.
    if mz_arr.ndim == 3 and x_arr.ndim == 2 and y_arr.ndim == 2:
        if x_arr.shape != mz_arr.shape[1:] or y_arr.shape != mz_arr.shape[1:]:
            raise ValueError("2D x, y shapes must match trailing (Ny, Nx) shape of 3D mz")
        x_arr = np.broadcast_to(x_arr[None, :, :], mz_arr.shape)
        y_arr = np.broadcast_to(y_arr[None, :, :], mz_arr.shape)

    mz_flat = mz_arr.ravel()
    x_flat = x_arr.ravel()
    y_flat = y_arr.ravel()
    n = mz_flat.size
    if n == 0:
        raise ValueError("mz, x, y must be non-empty")
    if x_flat.size != n or y_flat.size != n:
        raise ValueError("mz, x, y must have the same length")

    if volumes is None:
        vol_flat = np.ones(n, dtype=np.float64)
    else:
        vol_arr = np.asarray(volumes, dtype=np.float64)
        if vol_arr.ndim == 0:
            vol_val = float(vol_arr)
            if not math.isfinite(vol_val) or vol_val <= 0.0:
                raise ValueError("scalar volume must be finite and positive")
            vol_flat = np.full(n, vol_val, dtype=np.float64)
        else:
            vol_flat = vol_arr.ravel()
            if vol_flat.size != n:
                raise ValueError("volumes must match mz length")
            if not np.all(np.isfinite(vol_flat)) or np.any(vol_flat < 0.0):
                raise ValueError("volumes must be finite and non-negative")

    if active_mask is not None:
        mask_arr = np.asarray(active_mask, dtype=bool)
        if mask_arr.ndim == 2 and mz_arr.ndim == 3 and mask_arr.shape == mz_arr.shape[1:]:
            mask_arr = np.broadcast_to(mask_arr[None, :, :], mz_arr.shape)
        mask_flat = mask_arr.ravel()
        if mask_flat.size != n:
            raise ValueError("active_mask must match mz length")
        if not np.any(mask_flat):
            raise ValueError("active_mask contains no active cells")
        mz_flat = mz_flat[mask_flat]
        x_flat = x_flat[mask_flat]
        y_flat = y_flat[mask_flat]
        vol_flat = vol_flat[mask_flat]

    return mz_flat, x_flat, y_flat, vol_flat


def track_vortex_core(
    mz: NDArray[np.floating],
    x: NDArray[np.floating],
    y: NDArray[np.floating],
    *,
    power: float = DEFAULT_VORTEX_WEIGHT_POWER,
    method: str = "weighted_centroid",
    volumes: NDArray[np.floating] | None = None,
    active_mask: NDArray[np.bool_] | None = None,
) -> tuple[float, float]:
    """Estimate the vortex core position from spatially resolved m_z.

    The vortex core is located polarity-agnostically by identifying the
    extremum ``i* = argmax(|m_z|)``, setting ``P = sgn(m_z[i*])``, and
    computing the polarity-matched weighted centroid
    ``w_i = max(P * m_z[i], 0)^power * V_i``.

    Parameters
    ----------
    mz : ndarray, shape (N,), (Ny, Nx), or (Nz, Ny, Nx)
        Out-of-plane magnetization component at each node/cell.
    x : ndarray
        x-coordinates of each node/cell [m].
    y : ndarray
        y-coordinates of each node/cell [m].
    power : float
        Exponent for weighting.  Higher values sharpen localization.
        Default: 4.0.
    method : str
        ``"weighted_centroid"`` (default) or ``"max_mz"``.
    volumes : ndarray or float, optional
        Cell/nodal volumes [m^3] for non-uniform weighting.
    active_mask : ndarray of bool, optional
        Boolean mask restricting tracking to active magnetic cells.

    Returns
    -------
    (Xc, Yc) : tuple of float
        Estimated vortex core position [m].
    """
    if not math.isfinite(power) or power <= 0.0:
        raise ValueError("power must be finite and positive")

    mz_flat, x_flat, y_flat, vol_flat = _prepare_1d_sample_arrays(
        mz, x, y, volumes=volumes, active_mask=active_mask
    )

    idx_peak = int(np.argmax(np.abs(mz_flat)))
    if method == "max_mz":
        return float(x_flat[idx_peak]), float(y_flat[idx_peak])
    if method != "weighted_centroid":
        raise ValueError(f"unknown tracking method: {method!r}")

    peak_val = float(mz_flat[idx_peak])
    if not math.isfinite(peak_val) or abs(peak_val) < 1e-30:
        raise ValueError("all weights are zero — no vortex core detected")

    # Polarity-agnostic core weighting: eliminates +m_z-first bias for P = -1 cores
    # even when small positive edge canting is present.
    polarity = 1.0 if peak_val > 0.0 else -1.0
    w = (np.maximum(polarity * mz_flat, 0.0) ** power) * vol_flat
    total_w = float(np.sum(w))
    if total_w < 1e-30:
        raise ValueError("all weights are zero — no vortex core detected")

    xc = float(np.sum(x_flat * w) / total_w)
    yc = float(np.sum(y_flat * w) / total_w)
    return xc, yc


def extract_vortex_core_state(
    mx: NDArray[np.floating],
    my: NDArray[np.floating],
    mz: NDArray[np.floating],
    x: NDArray[np.floating],
    y: NDArray[np.floating],
    *,
    volumes: NDArray[np.floating] | None = None,
    active_mask: NDArray[np.bool_] | None = None,
    power: float = DEFAULT_VORTEX_WEIGHT_POWER,
    min_abs_mz: float = DEFAULT_VORTEX_MIN_ABS_MZ,
    chirality_inner_radius: float = DEFAULT_VORTEX_CHIRALITY_INNER_RADIUS_M,
) -> VortexCoreStateResult:
    """Extract the full canonical 5-field ``VortexCoreState`` record.

    Implements ``docs/physics/1040`` Eqs. (eq-1040-vortex-core-centroid) and
    (eq-1040-vortex-chirality):

    - ``i* = argmax |m_z|``; if ``|m_z[i*]| < min_abs_mz`` reports expelled state
      with ``polarity = 0, chirality = 0`` and ``NaN`` coordinates/radius.
    - ``P = sgn(m_z[i*])``, ``w_i = max(P * m_z[i], 0)^power * V_i``.
    - ``r_core = sqrt(sum(w_i * |r_i - X_c|^2) / sum(w_i))``.
    - Normalized circulation ``C_raw`` over ``|r_i - X_c| >= chirality_inner_radius``,
      with ``C = +1`` for CCW viewed from ``+z`` (= CW viewed from bottom ``-z``).
    - ``multi_core_detected`` flags a secondary ``|m_z| >= min_abs_mz`` peak
      separated beyond ``max(3 * r_core, 2 * chirality_inner_radius)``.
    """
    if not math.isfinite(power) or power <= 0.0:
        raise ValueError("power must be finite and positive")
    if not math.isfinite(min_abs_mz) or min_abs_mz < 0.0:
        raise ValueError("min_abs_mz must be finite and non-negative")
    if not math.isfinite(chirality_inner_radius) or chirality_inner_radius < 0.0:
        raise ValueError("chirality_inner_radius must be finite and non-negative")

    mz_arr = np.asarray(mz, dtype=np.float64)
    mx_arr = np.asarray(mx, dtype=np.float64)
    my_arr = np.asarray(my, dtype=np.float64)
    if mx_arr.size != mz_arr.size or my_arr.size != mz_arr.size:
        raise ValueError("mx, my, mz must have the same length")

    mz_flat, x_flat, y_flat, vol_flat = _prepare_1d_sample_arrays(
        mz_arr, x, y, volumes=volumes, active_mask=active_mask
    )
    mx_flat = mx_arr.ravel()
    my_flat = my_arr.ravel()
    if active_mask is not None:
        mask_arr = np.asarray(active_mask, dtype=bool)
        if mask_arr.ndim == 2 and mz_arr.ndim == 3 and mask_arr.shape == mz_arr.shape[1:]:
            mask_arr = np.broadcast_to(mask_arr[None, :, :], mz_arr.shape)
        mask_flat = mask_arr.ravel()
        mx_flat = mx_flat[mask_flat]
        my_flat = my_flat[mask_flat]

    abs_mz = np.abs(mz_flat)
    idx_peak = int(np.argmax(abs_mz))
    peak_val = float(mz_flat[idx_peak])
    peak_abs = abs(peak_val)

    if not math.isfinite(peak_abs) or peak_abs < min_abs_mz or peak_abs < 1e-30:
        return VortexCoreStateResult(
            x_m=float("nan"),
            y_m=float("nan"),
            polarity=0,
            chirality=0,
            core_radius_m=float("nan"),
            circulation_raw=0.0,
            peak_abs_mz=peak_abs,
            multi_core_detected=False,
        )

    polarity = 1 if peak_val > 0.0 else -1
    w = (np.maximum(float(polarity) * mz_flat, 0.0) ** power) * vol_flat
    total_w = float(np.sum(w))
    if total_w < 1e-30:
        return VortexCoreStateResult(
            x_m=float("nan"),
            y_m=float("nan"),
            polarity=0,
            chirality=0,
            core_radius_m=float("nan"),
            circulation_raw=0.0,
            peak_abs_mz=peak_abs,
            multi_core_detected=False,
        )

    xc = float(np.sum(x_flat * w) / total_w)
    yc = float(np.sum(y_flat * w) / total_w)

    dx = x_flat - xc
    dy = y_flat - yc
    r_sq = dx * dx + dy * dy
    core_radius_m = float(math.sqrt(max(0.0, float(np.sum(w * r_sq) / total_w))))
    r = np.sqrt(r_sq)

    annulus = r >= chirality_inner_radius
    if np.any(annulus):
        m_perp = np.hypot(mx_flat[annulus], my_flat[annulus])
        num = float(
            np.sum(vol_flat[annulus] * (dx[annulus] * my_flat[annulus] - dy[annulus] * mx_flat[annulus]))
        )
        den = float(np.sum(vol_flat[annulus] * r[annulus] * m_perp))
        circulation_raw = float(num / den) if den > 1e-30 else 0.0
    else:
        circulation_raw = 0.0

    if circulation_raw > 0.0:
        chirality = 1
    elif circulation_raw < 0.0:
        chirality = -1
    else:
        chirality = 0

    exclusion_radius = max(3.0 * core_radius_m, 2.0 * chirality_inner_radius)
    far_mask = r > exclusion_radius
    multi_core_detected = bool(np.any(abs_mz[far_mask] >= min_abs_mz)) if np.any(far_mask) else False

    return VortexCoreStateResult(
        x_m=xc,
        y_m=yc,
        polarity=polarity,
        chirality=chirality,
        core_radius_m=core_radius_m,
        circulation_raw=circulation_raw,
        peak_abs_mz=peak_abs,
        multi_core_detected=multi_core_detected,
    )


def core_orbit_radius(
    xc: NDArray[np.floating],
    yc: NDArray[np.floating],
    *,
    center: tuple[float, float] = (0.0, 0.0),
) -> NDArray[np.floating]:
    """Compute the orbital radius of the vortex core around a center point.

    Parameters
    ----------
    xc, yc : ndarray
        Time series of the vortex core position [m].
    center : tuple of 2 floats
        Center of the orbit (usually the disk center) [m].

    Returns
    -------
    ndarray
        Orbital radius at each time step [m].
    """
    xc = np.asarray(xc, dtype=np.float64)
    yc = np.asarray(yc, dtype=np.float64)
    return np.sqrt((xc - center[0]) ** 2 + (yc - center[1]) ** 2)


def core_phase(
    xc: NDArray[np.floating],
    yc: NDArray[np.floating],
    *,
    center: tuple[float, float] = (0.0, 0.0),
    unwrap: bool = True,
) -> NDArray[np.floating]:
    """Compute the angular phase of the vortex core orbit.

    Parameters
    ----------
    xc, yc : ndarray
        Time series of the vortex core position [m].
    center : tuple of 2 floats
        Center of the orbit [m].
    unwrap : bool
        If True, unwrap the phase for continuous tracking.

    Returns
    -------
    ndarray
        Phase angle [rad].
    """
    xc = np.asarray(xc, dtype=np.float64)
    yc = np.asarray(yc, dtype=np.float64)
    phi = np.arctan2(yc - center[1], xc - center[0])
    if unwrap:
        phi = np.unwrap(phi)
    return phi
