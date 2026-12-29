"""Read measured waveguide sections from authorized structured Zarr field series."""

from __future__ import annotations

from collections.abc import Mapping
from pathlib import Path
from typing import Any

import numpy as np

from fullmag.init.zarr_layouts import (
    LAYOUT_FULLMAG_FIELD_SERIES, LAYOUT_FULLMAG_STAGE_AUTOSAVE, LAYOUT_MUMAX3_TZYXC,
    attrs_to_dict, classify_zarr_state_layout, read_structured_zarr_state, split_zarr_array_path,
)

from .probes import CrossSectionProbeV1, project_transverse_modes, subtract_probe_equilibrium
from .sources import (
    _extract_times_and_kind_from_attrs, _native_layout, _open_zarr_root_and_closer, _select_native_fdm,
)
from .transport import PolylineWaveguide, StraightWaveguide


def _section_geometry(guide: Any, positions: np.ndarray, transverse: np.ndarray) -> np.ndarray:
    if isinstance(guide, StraightWaveguide):
        tangent = np.asarray(guide.direction, dtype=float)
        tangent /= np.linalg.norm(tangent)
        normal = np.array([-tangent[1], tangent[0]])
        center = np.asarray(guide.origin_m)[None, :] + positions[:, None] * tangent[None, :]
        return center[:, None, :] + transverse[None, :, None] * normal[None, None, :]
    if isinstance(guide, PolylineWaveguide):
        points = np.asarray(guide.centerline_points_m, dtype=float)
        segments = np.diff(points, axis=0)
        lengths = np.linalg.norm(segments, axis=1)
        cumulative = np.r_[0.0, np.cumsum(lengths)]
        if np.any(positions < 0) or np.any(positions > cumulative[-1]):
            raise ValueError("Polyline probe positions must lie on the centerline")
        if np.any(np.isclose(positions[:, None], cumulative[1:-1], rtol=0, atol=1e-15)):
            raise ValueError("A probe at a polyline corner has no unique normal")
        indices = np.clip(np.searchsorted(cumulative, positions, side="right") - 1, 0, len(lengths) - 1)
        tangents = segments[indices] / lengths[indices, None]
        normals = np.column_stack((-tangents[:, 1], tangents[:, 0]))
        center = points[indices] + (positions - cumulative[indices])[:, None] * tangents
        return center[:, None, :] + transverse[None, :, None] * normals[:, None, :]
    raise ValueError("Measured probes currently require a straight guide or explicit polyline")


def read_waveguide_sections(source: Any, support: Any, guide: Any, settings: Mapping[str, Any],
                            *, reference: bool = False) -> dict[str, Any]:
    """Extract synchronized transverse profiles without changing the source store."""
    if source.source_kind not in ("zarr", "zarr_zip") or not source.path:
        raise ValueError("Waveguide probes require a file-backed structured Zarr field series")
    if support.discretization != "fdm" or support.plane != "xy" or support.orientation_sign != 1:
        raise ValueError("Waveguide probes currently require an unflipped FDM xy plane")
    if settings.get("full_grid_is_waveguide") is not True and settings.get("sections_in_selected_object") is not True:
        raise ValueError("Confirm full_grid_is_waveguide or sections_in_selected_object")
    if support.layer_index is None:
        raise ValueError("Waveguide probes require an explicit FDM layer")
    try:
        from scipy.ndimage import map_coordinates
    except ImportError as exc:
        raise RuntimeError("Measured waveguide probes require scipy") from exc

    left = np.asarray(settings["left_s_m"], dtype=float)
    right = np.asarray(settings["right_s_m"], dtype=float)
    if (left.ndim != 1 or right.ndim != 1 or len(left) < 1 or len(right) < 1 or
        not np.all(np.isfinite(np.r_[left, right])) or np.any(np.diff(left) <= 0) or
        np.any(np.diff(right) <= 0) or left[-1] >= right[0]):
        raise ValueError("Probe positions must be finite, increasing and separated by side")
    count = settings.get("transverse_samples")
    if isinstance(count, bool) or not isinstance(count, int) or count < 2 or count > 2048:
        raise ValueError("transverse_samples must be an integer in [2, 2048]")
    if not isinstance(guide, (StraightWaveguide, PolylineWaveguide)):
        raise ValueError("Measured probes require a straight guide or explicit polyline")
    width = guide.width_m
    transverse = ((np.arange(count) + 0.5) / count - 0.5) * width
    positions = np.r_[left, right]
    xy = _section_geometry(guide, positions, transverse)

    store, array_path = split_zarr_array_path(Path(source.path).resolve())
    root, close, _ = _open_zarr_root_and_closer(store)
    try:
        dataset = array_path if array_path is not None else source.dataset_id
        if dataset and ".." in Path(dataset).parts:
            raise ValueError("Unsafe Zarr dataset path")
        if dataset == "root":
            dataset = ""
        target = root[dataset] if dataset else root
        array_attrs = attrs_to_dict(getattr(target, "attrs", {}))
        store_attrs = attrs_to_dict(getattr(root, "attrs", {}))
        layout = classify_zarr_state_layout(tuple(target.shape), array_attrs)
        if layout not in (LAYOUT_FULLMAG_FIELD_SERIES, LAYOUT_FULLMAG_STAGE_AUTOSAVE, LAYOUT_MUMAX3_TZYXC):
            raise ValueError("Waveguide probes require a time-dependent field series")
        nt = int(target.shape[0])
        times, kind = _extract_times_and_kind_from_attrs({**store_attrs, **array_attrs}, nt)
        if kind != "physical_s" or any(t is None or not np.isfinite(t) for t in times):
            raise ValueError("Waveguide probes require recorded physical timestamps")
        times = np.asarray(times, dtype=float)
        if nt < 3 or np.any(np.diff(times) <= 0):
            raise ValueError("Waveguide probe timestamps must be strictly increasing")
        eq_key = "reference_equilibrium_frame_index" if reference else "equilibrium_frame_index"
        eq_index = settings.get(eq_key)
        if isinstance(eq_index, bool) or not isinstance(eq_index, int) or not 0 <= eq_index < nt:
            raise ValueError(f"{eq_key} must identify the measured equilibrium frame")
        first = read_structured_zarr_state(target, array_attrs=array_attrs, store_attrs=store_attrs,
                                           sample=eq_index, label=str(dataset))
        # Continuous stores have one physical grid per stage. For multilayer
        # FDM the saved row concatenates native layer grids, not the common
        # convolution grid. Resolve exactly the same owner used by tracking.
        native_attrs = array_attrs if dataset and dataset.strip("/").startswith("stages/") else {**store_attrs, **array_attrs}
        native_layout = _native_layout(native_attrs)
        native = None
        if native_layout is not None:
            native = _select_native_fdm(
                native_layout, requested_object=support.object_id, supplied_mask=None,
                supplied_periodic=tuple(support.periodic_axes), plane="xy",
                orientation_sign=1, total_values=len(first.values),
            )
            grid, spacing, origin = native.grid, native.spacing, native.origin
        else:
            if first.grid_shape is None or first.grid_spacing is None or first.grid_origin is None or not first.origin_explicit:
                raise ValueError("Waveguide probes require explicit FDM grid origin and spacing")
            grid, spacing, origin = first.grid_shape, first.grid_spacing, first.grid_origin
        nx, ny, nz = grid
        dx, dy, dz = spacing
        ox, oy, oz = origin
        layer = int(support.layer_index)
        if not 0 <= layer < nz:
            raise ValueError("Waveguide probe layer is outside the grid")
        x_index = (xy[..., 0] - ox) / dx - 0.5
        y_index = (xy[..., 1] - oy) / dy - 0.5
        if np.any(x_index < -1e-9) or np.any(x_index > nx - 1 + 1e-9) or np.any(y_index < -1e-9) or np.any(y_index > ny - 1 + 1e-9):
            raise ValueError("Probe sections extend outside the measured grid cell centers")
        if nt * len(positions) * count * 3 > 30_000_000:
            raise ValueError("Requested probe series exceeds the worker memory limit")
        coords = np.stack((np.clip(y_index, 0, ny - 1), np.clip(x_index, 0, nx - 1)))
        if support.active_mask is not None:
            mask = np.asarray(support.active_mask, dtype=float)
            if mask.shape != (ny, nx):
                raise ValueError("Waveguide support mask differs from the native grid")
            sampled_mask = map_coordinates(mask, coords, order=1, mode="nearest")
            if np.any(sampled_mask < 1.0 - 1e-12):
                raise ValueError("Waveguide sections cross inactive or unowned cells")
        if support.roi_bounds_uv_m is not None:
            u_min, u_max, v_min, v_max = support.roi_bounds_uv_m
            if (np.any(xy[..., 0] < u_min) or np.any(xy[..., 0] > u_max)
                    or np.any(xy[..., 1] < v_min) or np.any(xy[..., 1] > v_max)):
                raise ValueError("Waveguide sections extend outside the selected ROI")
        values = np.empty((nt, len(positions), count, 3), dtype=np.float64)
        for i in range(nt):
            state = first if i == eq_index else read_structured_zarr_state(
                target, array_attrs=array_attrs, store_attrs=store_attrs, sample=i, label=str(dataset))
            if state.grid_shape != first.grid_shape or state.grid_spacing != first.grid_spacing or state.grid_origin != first.grid_origin:
                raise ValueError("Waveguide grid changed during the measured series")
            raw_values = np.asarray(state.values, dtype=float)
            if native is not None:
                raw_values = raw_values[native.offset:native.offset + native.count]
            volume = raw_values.reshape(nz, ny, nx, 3)[layer]
            for component in range(3):
                values[i, :, :, component] = map_coordinates(volume[..., component], coords, order=1, mode="nearest")
        if not np.all(np.isfinite(values)) or np.any(np.linalg.norm(values[eq_index], axis=-1) < 0.5):
            raise ValueError("Waveguide sections contain invalid or nonmagnetic equilibrium cells")
        geometry = {"grid_shape": list(grid), "spacing_m": list(spacing),
                    "origin_m": list(origin), "layer_index": layer, "object_id": support.object_id,
                    "periodic_axes": list(support.periodic_axes)}
    finally:
        close()

    component = settings.get("component", "x")
    if component not in ("x", "y", "z", "tangent_1", "tangent_2"):
        raise ValueError("Unsupported probe magnetization component")
    profiles = settings.get("mode_profiles")
    branch_ids = settings.get("branch_ids")
    n_modes = settings.get("n_modes", 1)
    if isinstance(n_modes, bool) or not isinstance(n_modes, int) or n_modes < 1 or n_modes > count:
        raise ValueError("n_modes must be an integer within the transverse sample count")
    signals = []
    for j, position in enumerate(positions):
        probe = CrossSectionProbeV1(
            probe_id=f"section-{j}", position_s_m=float(position), transverse_coords_m=transverse,
            quadrature_weights_m=np.full(count, width / count), times_s=times,
            magnetization=values[:, j], equilibrium_m=values[eq_index, j],
            side="left" if j < len(left) else "right",
        )
        fluct = subtract_probe_equilibrium(probe, component=component)
        projection = project_transverse_modes(
            fluct, mode_profiles=np.asarray(profiles, dtype=float) if profiles is not None else None,
            branch_ids=branch_ids, n_modes=n_modes, waveguide_width_m=width, origin_y_m=-width / 2,
            boundary_condition=settings.get("boundary_condition", "free"),
        )
        signals.append(projection.branch_signals)
    stacked = np.stack(signals, axis=1)
    return {"times_s": times, "left_planes_m": left, "right_planes_m": right,
            "left_branch_signals": stacked[:, :len(left)], "right_branch_signals": stacked[:, len(left):],
            "geometry": geometry, "equilibrium_frame_index": eq_index,
            "component": component, "basis": "supplied" if profiles is not None else "analytic_transverse"}
