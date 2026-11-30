"""2D pixelwise spatial FFT mode maps and moving-aperture core-local energy.

Implements the offline post-processing contracts from
``docs/physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md``:

- ``compute_spatial_fft_mode_map`` (§2.4, Eq. eq-1040-spatial-fft):
  validates strict uniform temporal sampling (jitter ``<= 1e-6 * dt_s``),
  applies coherent-gain-normalized temporal windowing, and computes per-pixel
  complex Fourier coefficients, amplitude maps ``|m_tilde(x, y, f)|``, and
  phase maps ``arg(m_tilde(x, y, f))``.
- ``compute_core_local_energy`` (§2.3, Eq. eq-1040-core-local-energy):
  integrates local micromagnetic energy density inside a moving cylindrical
  aperture of radius ``r_ap = 16 nm`` (default) centered on the tracked vortex
  core position ``(core_x_m, core_y_m)``.
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass
import math
from typing import Literal

import numpy as np
from numpy.typing import NDArray

DEFAULT_CORE_ENERGY_APERTURE_RADIUS_M: float = 16.0e-9
DEFAULT_MAX_DT_JITTER_REL: float = 1.0e-6

_VALID_WINDOWS = ("hann", "hamming", "blackman", "rectangular")
_VALID_COMPONENTS = ("x", "y", "z", "norm")
_COMPONENT_INDEX = {"x": 0, "y": 1, "z": 2}
_VALID_Z_REDUCE = ("mean", "midplane", "none")


@dataclass(frozen=True)
class SpatialFftModeMapResult:
    """Pixelwise 2D (or 3D) spatial FFT amplitude and phase mode maps."""

    frequencies_hz: NDArray[np.float64]
    amplitude_map: NDArray[np.float64]
    phase_map: NDArray[np.float64]
    complex_spectrum: NDArray[np.complex128]
    global_spectrum: NDArray[np.float64]
    peak_frequencies_hz: NDArray[np.float64]
    dt_s: float
    window: str
    component: str


@dataclass(frozen=True)
class CoreLocalEnergyResult:
    """Moving-aperture core-local micromagnetic energy integral."""

    total_j: float | NDArray[np.float64]
    components_j: dict[str, float | NDArray[np.float64]]
    cell_count: int | NDArray[np.int64]
    aperture_radius_m: float
    core_x_m: float | NDArray[np.float64]
    core_y_m: float | NDArray[np.float64]


def _make_window(name: str, nt: int) -> NDArray[np.float64]:
    if name not in _VALID_WINDOWS:
        raise ValueError(
            f"window must be one of {_VALID_WINDOWS}, got {name!r}"
        )
    if name == "hann":
        w = np.hanning(nt)
    elif name == "hamming":
        w = np.hamming(nt)
    elif name == "blackman":
        w = np.blackman(nt)
    else:
        w = np.ones(nt, dtype=np.float64)
    mean_w = float(np.mean(w))
    if mean_w <= 0.0:
        raise ValueError(f"window {name!r} has non-positive coherent gain for nt={nt}")
    return (w / mean_w).astype(np.float64, copy=False)


def _extract_component(
    values: NDArray[np.float64],
    axis: int,
    component: str,
) -> NDArray[np.float64]:
    if component == "norm":
        return np.linalg.norm(values, axis=axis)
    return np.take(values, _COMPONENT_INDEX[component], axis=axis)


def _reduce_z(
    values: NDArray[np.float64],
    z_reduce: str,
) -> NDArray[np.float64]:
    if z_reduce == "mean":
        return np.mean(values, axis=1)
    if z_reduce == "midplane":
        return values[:, values.shape[1] // 2, :, :]
    return values


def compute_spatial_fft_mode_map(
    snapshots: NDArray[np.floating],
    timestamps_s: Sequence[float] | NDArray[np.floating],
    *,
    component: Literal["x", "y", "z", "norm"] | None = None,
    window: Literal["hann", "hamming", "blackman", "rectangular"] = "hann",
    detrend_mean: bool = True,
    frequencies_hz: Sequence[float] | NDArray[np.floating] | None = None,
    z_reduce: Literal["mean", "midplane", "none"] = "mean",
    active_mask: NDArray[np.bool_] | None = None,
    max_dt_jitter_rel: float = DEFAULT_MAX_DT_JITTER_REL,
    top_peaks: int = 5,
) -> SpatialFftModeMapResult:
    """Compute pixelwise 2D spatial FFT amplitude and phase mode maps.

    Parameters
    ----------
    snapshots : ndarray
        Uniformly sampled magnetization (or scalar) time series with time along
        axis 0. Accepted layouts:

        - ``(Nt, Ny, Nx)``: scalar 2D component snapshots.
        - ``(Nt, Ny, Nx, 3)``: vector 2D snapshots (AoS).
        - ``(Nt, 3, Ny, Nx)``: vector 2D snapshots (SoA) when ``component`` is set,
          otherwise ``(Nt, Nz, Ny, Nx)`` scalar 3D snapshots.
        - ``(Nt, Nz, Ny, Nx)``: scalar 3D snapshots (reduced via ``z_reduce``).
        - ``(Nt, Nz, Ny, Nx, 3)`` or ``(Nt, 3, Nz, Ny, Nx)``: vector 3D snapshots.
    timestamps_s : sequence of float
        Strictly uniform sample timestamps [s]. Any timestamp jitter exceeding
        ``max_dt_jitter_rel * median(diff(timestamps_s))`` raises ``ValueError``.
    component : {"x", "y", "z", "norm"}, optional
        Vector component to extract for 3-component vector inputs (defaults to
        ``"z"`` for vector inputs and ``"scalar"`` for pre-extracted scalar maps).
    window : {"hann", "hamming", "blackman", "rectangular"}
        Coherent-gain-normalized temporal taper window ``W_n`` (default ``"hann"``).
    detrend_mean : bool
        Subtract the temporal mean per pixel before windowing (default ``True``).
    frequencies_hz : sequence of float, optional
        Optional target frequencies [Hz] to select (snapped to the nearest FFT
        bin within ``[0, f_nyquist]``).
    z_reduce : {"mean", "midplane", "none"}
        Through-thickness reduction applied to 3D inputs (default ``"mean"``).
    active_mask : ndarray of bool, optional
        Spatial mask of active magnetic cells; inactive pixels are zeroed in
        the spectrum and excluded from ``global_spectrum``.
    max_dt_jitter_rel : float
        Maximum permitted relative timestamp jitter (default ``1e-6``).
    top_peaks : int
        Number of non-DC peak frequencies to report in ``peak_frequencies_hz``.

    Returns
    -------
    SpatialFftModeMapResult
    """
    if component is not None and component not in _VALID_COMPONENTS:
        raise ValueError(
            f"component must be one of {_VALID_COMPONENTS}, got {component!r}"
        )
    if window not in _VALID_WINDOWS:
        raise ValueError(
            f"window must be one of {_VALID_WINDOWS}, got {window!r}"
        )
    if z_reduce not in _VALID_Z_REDUCE:
        raise ValueError(
            f"z_reduce must be one of {_VALID_Z_REDUCE}, got {z_reduce!r}"
        )
    if not math.isfinite(max_dt_jitter_rel) or max_dt_jitter_rel < 0.0:
        raise ValueError("max_dt_jitter_rel must be finite and non-negative")
    if top_peaks < 0:
        raise ValueError("top_peaks must be non-negative")

    t_arr = np.asarray(timestamps_s, dtype=np.float64)
    if t_arr.ndim != 1 or t_arr.size < 4:
        raise ValueError("timestamps_s must be a 1D sequence with at least 4 samples")
    if not np.all(np.isfinite(t_arr)):
        raise ValueError("timestamps_s must contain only finite values")

    dts = np.diff(t_arr)
    if np.any(dts <= 0.0):
        raise ValueError("timestamps_s must be strictly increasing")
    dt_med = float(np.median(dts))
    max_rel_jitter = float(np.max(np.abs(dts - dt_med))) / dt_med
    if max_rel_jitter > max_dt_jitter_rel:
        raise ValueError(
            "nonuniform snapshot timestamps: max |dt - dt_s| / dt_s = "
            f"{max_rel_jitter:.3e} exceeds tolerance {max_dt_jitter_rel:.3e}"
        )

    snap_arr = np.asarray(snapshots, dtype=np.float64)
    nt = t_arr.size
    if snap_arr.ndim < 3 or snap_arr.shape[0] != nt:
        raise ValueError(
            f"snapshots must have at least 3 dimensions with leading axis Nt={nt}, "
            f"got shape {snap_arr.shape}"
        )
    if not np.all(np.isfinite(snap_arr)):
        raise ValueError("snapshots must contain only finite values")

    if snap_arr.ndim == 3:
        field = snap_arr
        resolved_component = component if component is not None else "scalar"
    elif snap_arr.ndim == 4:
        if snap_arr.shape[-1] == 3:
            resolved_component = component if component is not None else "z"
            field = _extract_component(snap_arr, axis=-1, component=resolved_component)
        elif snap_arr.shape[1] == 3 and component is not None:
            resolved_component = component
            field = _extract_component(snap_arr, axis=1, component=resolved_component)
        else:
            resolved_component = component if component is not None else "scalar"
            field = _reduce_z(snap_arr, z_reduce)
    elif snap_arr.ndim == 5:
        if snap_arr.shape[-1] == 3:
            resolved_component = component if component is not None else "z"
            comp_3d = _extract_component(snap_arr, axis=-1, component=resolved_component)
            field = _reduce_z(comp_3d, z_reduce)
        elif snap_arr.shape[1] == 3:
            resolved_component = component if component is not None else "z"
            comp_3d = _extract_component(snap_arr, axis=1, component=resolved_component)
            field = _reduce_z(comp_3d, z_reduce)
        else:
            raise ValueError(
                f"5D snapshots must have vector component axis of size 3 at axis 1 or -1, "
                f"got shape {snap_arr.shape}"
            )
    else:
        raise ValueError(f"unsupported snapshots dimensionality {snap_arr.ndim}")

    spatial_shape = field.shape[1:]
    mask_spatial: NDArray[np.bool_] | None = None
    if active_mask is not None:
        mask_arr = np.asarray(active_mask, dtype=bool)
        if mask_arr.shape != spatial_shape:
            if (
                mask_arr.ndim == 3
                and len(spatial_shape) == 2
                and mask_arr.shape[1:] == spatial_shape
            ):
                mask_arr = np.any(mask_arr, axis=0)
            else:
                raise ValueError(
                    f"active_mask shape {mask_arr.shape} does not match spatial shape {spatial_shape}"
                )
        if not np.any(mask_arr):
            raise ValueError("active_mask contains no active pixels")
        mask_spatial = mask_arr

    work = field - np.mean(field, axis=0, keepdims=True) if detrend_mean else field.copy()
    win = _make_window(window, nt)
    win_view = win.reshape((nt,) + (1,) * (work.ndim - 1))
    windowed = work * win_view

    # Exact Eq. (eq-1040-spatial-fft): (1 / Nt) * sum_n W_n * delta_m * exp(-i 2 pi k n / Nt)
    complex_spec = (np.fft.rfft(windowed, axis=0) / float(nt)).astype(
        np.complex128, copy=False
    )
    freqs_all = np.fft.rfftfreq(nt, d=dt_med).astype(np.float64, copy=False)

    if mask_spatial is not None:
        complex_spec = np.where(mask_spatial[None, ...], complex_spec, 0.0 + 0.0j)

    if frequencies_hz is not None:
        req = np.asarray(frequencies_hz, dtype=np.float64)
        if req.ndim != 1 or req.size == 0:
            raise ValueError("frequencies_hz must be a non-empty 1D sequence when provided")
        if not np.all(np.isfinite(req)) or np.any(req < 0.0):
            raise ValueError("frequencies_hz must contain finite non-negative frequencies")
        f_nyq = float(freqs_all[-1])
        if np.any(req > f_nyq * (1.0 + 1e-12)):
            raise ValueError(
                f"requested frequency exceeds Nyquist limit {f_nyq:.6e} Hz"
            )
        bin_indices = np.array(
            [int(np.argmin(np.abs(freqs_all - f_target))) for f_target in req],
            dtype=np.int64,
        )
        freqs_out = freqs_all[bin_indices]
        complex_spec = complex_spec[bin_indices]
    else:
        freqs_out = freqs_all

    amplitude_map = np.abs(complex_spec).astype(np.float64, copy=False)
    phase_map = np.angle(complex_spec).astype(np.float64, copy=False)
    if mask_spatial is not None:
        phase_map = np.where(mask_spatial[None, ...], phase_map, 0.0)

    spatial_axes = tuple(range(1, amplitude_map.ndim))
    if mask_spatial is not None:
        active_count = float(np.sum(mask_spatial))
        global_spec = np.sqrt(
            np.sum(amplitude_map * amplitude_map, axis=spatial_axes) / active_count
        )
    else:
        global_spec = np.sqrt(np.mean(amplitude_map * amplitude_map, axis=spatial_axes))

    non_dc = np.where(freqs_out > 0.0)[0]
    if top_peaks == 0 or non_dc.size == 0:
        peak_freqs = np.empty(0, dtype=np.float64)
    else:
        order = non_dc[np.argsort(global_spec[non_dc])[::-1]]
        peak_freqs = freqs_out[order[:top_peaks]].astype(np.float64, copy=False)

    return SpatialFftModeMapResult(
        frequencies_hz=freqs_out,
        amplitude_map=amplitude_map,
        phase_map=phase_map,
        complex_spectrum=complex_spec,
        global_spectrum=global_spec.astype(np.float64, copy=False),
        peak_frequencies_hz=peak_freqs,
        dt_s=dt_med,
        window=window,
        component=resolved_component,
    )


def _broadcast_xy_to_spatial(
    x_coords_m: NDArray[np.float64],
    y_coords_m: NDArray[np.float64],
    spatial_shape: tuple[int, ...],
) -> tuple[NDArray[np.float64], NDArray[np.float64]]:
    if x_coords_m.shape == spatial_shape and y_coords_m.shape == spatial_shape:
        return x_coords_m, y_coords_m
    if (
        len(spatial_shape) == 3
        and x_coords_m.shape == spatial_shape[1:]
        and y_coords_m.shape == spatial_shape[1:]
    ):
        return (
            np.broadcast_to(x_coords_m[None, :, :], spatial_shape),
            np.broadcast_to(y_coords_m[None, :, :], spatial_shape),
        )
    if (
        len(spatial_shape) == 1
        and x_coords_m.size == spatial_shape[0]
        and y_coords_m.size == spatial_shape[0]
    ):
        return x_coords_m.ravel(), y_coords_m.ravel()
    raise ValueError(
        f"x_coords_m {x_coords_m.shape} and y_coords_m {y_coords_m.shape} are "
        f"incompatible with spatial shape {spatial_shape}"
    )


def _prepare_volume_array(
    cell_volume_m3: float | NDArray[np.floating],
    spatial_shape: tuple[int, ...],
) -> NDArray[np.float64]:
    vol = np.asarray(cell_volume_m3, dtype=np.float64)
    if vol.ndim == 0:
        val = float(vol)
        if not math.isfinite(val) or val <= 0.0:
            raise ValueError("cell_volume_m3 must be finite and positive")
        return np.full(spatial_shape, val, dtype=np.float64)
    if vol.shape != spatial_shape:
        if len(spatial_shape) == 1 and vol.size == spatial_shape[0]:
            vol = vol.ravel()
        else:
            raise ValueError(
                f"cell_volume_m3 shape {vol.shape} does not match spatial shape {spatial_shape}"
            )
    if not np.all(np.isfinite(vol)) or np.any(vol < 0.0):
        raise ValueError("cell_volume_m3 entries must be finite and non-negative")
    return vol


def _prepare_active_mask(
    active_mask: NDArray[np.bool_] | None,
    spatial_shape: tuple[int, ...],
) -> NDArray[np.bool_] | None:
    if active_mask is None:
        return None
    mask = np.asarray(active_mask, dtype=bool)
    if mask.shape == spatial_shape:
        return mask
    if len(spatial_shape) == 3 and mask.shape == spatial_shape[1:]:
        return np.broadcast_to(mask[None, :, :], spatial_shape)
    if len(spatial_shape) == 1 and mask.size == spatial_shape[0]:
        return mask.ravel()
    raise ValueError(
        f"active_mask shape {mask.shape} does not match spatial shape {spatial_shape}"
    )


def compute_core_local_energy(
    energy_density_j_per_m3: NDArray[np.floating] | Mapping[str, NDArray[np.floating]],
    x_coords_m: NDArray[np.floating],
    y_coords_m: NDArray[np.floating],
    core_x_m: float | Sequence[float] | NDArray[np.floating],
    core_y_m: float | Sequence[float] | NDArray[np.floating],
    cell_volume_m3: float | NDArray[np.floating],
    *,
    aperture_radius: float = DEFAULT_CORE_ENERGY_APERTURE_RADIUS_M,
    active_mask: NDArray[np.bool_] | None = None,
) -> CoreLocalEnergyResult:
    """Integrate micromagnetic energy density inside a moving circular aperture.

    Implements ``docs/physics/1040`` Eq. (eq-1040-core-local-energy):

    .. math::

        E_{\\mathrm{core}}(\\mathbf{X}_c, t) =
            \\int_{|\\mathbf{r}_\\perp - \\mathbf{X}_c(t)| \\le r_{\\mathrm{ap}}}
            e_{\\mathrm{total}}(\\mathbf{r}, t)\\,\\mathrm{d}V

    Parameters
    ----------
    energy_density_j_per_m3 : ndarray or mapping of str -> ndarray
        Local energy density [J/m^3]. For single-frame evaluation, shape is
        ``(N,)``, ``(Ny, Nx)``, or ``(Nz, Ny, Nx)``. For time-series evaluation
        (when ``core_x_m`` and ``core_y_m`` are 1D sequences of length ``Nt``),
        leading axis is ``Nt``: ``(Nt, N)``, ``(Nt, Ny, Nx)``, or
        ``(Nt, Nz, Ny, Nx)``. When a mapping is supplied (e.g.
        ``{"ex": ..., "demag": ..., "total": ...}``), every term is integrated
        identically over the moving aperture.
    x_coords_m, y_coords_m : ndarray
        In-plane cell/node coordinates [m]. For 3D ``(Nz, Ny, Nx)`` fields,
        2D ``(Ny, Nx)`` coordinates broadcast cylindrically across all z-layers.
    core_x_m, core_y_m : float or 1D sequence of float
        Tracked vortex core position(s) [m]. ``NaN`` indicates an expelled core
        and produces ``NaN`` energy with ``cell_count = 0``.
    cell_volume_m3 : float or ndarray
        Cell/nodal volume(s) [m^3].
    aperture_radius : float
        Moving cylindrical integration radius ``r_ap`` [m] (default ``16e-9`` m,
        matching INL Fig. 32). Must be finite and strictly positive.
    active_mask : ndarray of bool, optional
        Boolean mask restricting integration to active magnetic cells.

    Returns
    -------
    CoreLocalEnergyResult
    """
    ap_r = float(aperture_radius)
    if not math.isfinite(ap_r) or ap_r <= 0.0:
        raise ValueError("aperture_radius must be finite and positive")

    x_arr = np.asarray(x_coords_m, dtype=np.float64)
    y_arr = np.asarray(y_coords_m, dtype=np.float64)
    if not np.all(np.isfinite(x_arr)) or not np.all(np.isfinite(y_arr)):
        raise ValueError("x_coords_m and y_coords_m must contain only finite values")

    cx_arr = np.asarray(core_x_m, dtype=np.float64)
    cy_arr = np.asarray(core_y_m, dtype=np.float64)
    if cx_arr.shape != cy_arr.shape or cx_arr.ndim > 1:
        raise ValueError("core_x_m and core_y_m must be matching scalars or 1D arrays")
    is_time_series = cx_arr.ndim == 1

    if isinstance(energy_density_j_per_m3, Mapping):
        if not energy_density_j_per_m3:
            raise ValueError("energy_density_j_per_m3 mapping must be non-empty")
        comp_arrays: dict[str, NDArray[np.float64]] = {
            str(key): np.asarray(val, dtype=np.float64)
            for key, val in energy_density_j_per_m3.items()
        }
        ref_shape = next(iter(comp_arrays.values())).shape
        for key, arr in comp_arrays.items():
            if arr.shape != ref_shape:
                raise ValueError(
                    f"energy density component {key!r} shape {arr.shape} "
                    f"does not match reference shape {ref_shape}"
                )
    else:
        arr = np.asarray(energy_density_j_per_m3, dtype=np.float64)
        comp_arrays = {"total": arr}
        ref_shape = arr.shape

    for key, arr in comp_arrays.items():
        if not np.all(np.isfinite(arr)):
            raise ValueError(f"energy density component {key!r} contains non-finite values")

    if is_time_series:
        nt = cx_arr.size
        if nt == 0:
            raise ValueError("core_x_m and core_y_m must be non-empty")
        if len(ref_shape) < 2 or ref_shape[0] != nt:
            raise ValueError(
                f"time-series energy_density must have leading axis Nt={nt}, got {ref_shape}"
            )
        spatial_shape = ref_shape[1:]
    else:
        if len(ref_shape) < 1:
            raise ValueError("energy_density_j_per_m3 must have at least 1 spatial dimension")
        spatial_shape = ref_shape

    x_sp, y_sp = _broadcast_xy_to_spatial(x_arr, y_arr, spatial_shape)
    vol_sp = _prepare_volume_array(cell_volume_m3, spatial_shape)
    mask_sp = _prepare_active_mask(active_mask, spatial_shape)
    ap_r_sq = ap_r * ap_r

    if not is_time_series:
        cx_val = float(cx_arr)
        cy_val = float(cy_arr)
        if not (math.isfinite(cx_val) and math.isfinite(cy_val)):
            nan_comps = {k: float("nan") for k in comp_arrays}
            return CoreLocalEnergyResult(
                total_j=float("nan"),
                components_j=nan_comps,
                cell_count=0,
                aperture_radius_m=ap_r,
                core_x_m=cx_val,
                core_y_m=cy_val,
            )
        in_ap = ((x_sp - cx_val) ** 2 + (y_sp - cy_val) ** 2) <= ap_r_sq
        if mask_sp is not None:
            in_ap &= mask_sp
        count = int(np.sum(in_ap))
        components_out: dict[str, float | NDArray[np.float64]] = {
            k: float(np.sum(arr[in_ap] * vol_sp[in_ap]))
            for k, arr in comp_arrays.items()
        }
        total_val = (
            float(components_out["total"])
            if "total" in components_out
            else float(sum(float(v) for v in components_out.values()))
        )
        return CoreLocalEnergyResult(
            total_j=total_val,
            components_j=components_out,
            cell_count=count,
            aperture_radius_m=ap_r,
            core_x_m=cx_val,
            core_y_m=cy_val,
        )

    # Time-series evaluation
    nt = cx_arr.size
    counts = np.zeros(nt, dtype=np.int64)
    comp_traces: dict[str, NDArray[np.float64]] = {
        k: np.full(nt, np.nan, dtype=np.float64) for k in comp_arrays
    }
    for idx in range(nt):
        cx_val = float(cx_arr[idx])
        cy_val = float(cy_arr[idx])
        if not (math.isfinite(cx_val) and math.isfinite(cy_val)):
            continue
        in_ap = ((x_sp - cx_val) ** 2 + (y_sp - cy_val) ** 2) <= ap_r_sq
        if mask_sp is not None:
            in_ap &= mask_sp
        counts[idx] = int(np.sum(in_ap))
        vol_sel = vol_sp[in_ap]
        for k, arr in comp_arrays.items():
            comp_traces[k][idx] = float(np.sum(arr[idx][in_ap] * vol_sel))

    if "total" in comp_traces:
        total_trace = comp_traces["total"].copy()
    else:
        total_trace = np.sum(
            np.stack(list(comp_traces.values()), axis=0), axis=0
        ).astype(np.float64, copy=False)

    return CoreLocalEnergyResult(
        total_j=total_trace,
        components_j=dict(comp_traces),
        cell_count=counts,
        aperture_radius_m=ap_r,
        core_x_m=cx_arr.copy(),
        core_y_m=cy_arr.copy(),
    )
