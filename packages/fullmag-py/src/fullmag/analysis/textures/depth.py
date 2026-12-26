"""Through-thickness z-stack 3D skyrmion-tube and vortex-line linking (tilt, bow, twist, continuity)."""

from __future__ import annotations

from dataclasses import dataclass
import math
from typing import Any, Sequence

import numpy as np

from .detectors import detect_textures
from .models import (
    QualityCode,
    TextureConfigV1,
    TextureDetectionV1,
    TextureFrameResultV1,
    TextureFrameV1,
    deterministic_id,
    merge_reason_codes,
    primary_quality,
)
from .periodic import PeriodicDomain2D


def fdm_weighted_mean(
    charges: Sequence[float | None],
    weights_m: Sequence[float],
) -> float | None:
    """Thickness-weighted mean matching ``topological_charge.rs::fdm_weighted_mean`` (no endpoint trapezoid)."""
    if len(charges) == 0 or len(charges) != len(weights_m):
        return None
    w_sum = 0.0
    t_weight = 0.0
    for q, w in zip(charges, weights_m):
        if q is None or not math.isfinite(q):
            return None
        wf = float(w)
        if not math.isfinite(wf) or wf <= 0.0:
            return None
        w_sum += float(q) * wf
        t_weight += wf
    if not math.isfinite(t_weight) or t_weight <= 0.0:
        return None
    val = w_sum / t_weight
    return val if math.isfinite(val) else None


@dataclass(frozen=True)
class TextureDepthTubeV1:
    """One 3D skyrmion tube or vortex filament linked across planar thickness cuts."""

    tube_id: str
    object_id: str
    texture_class: str
    slice_indices: tuple[int, ...]
    slice_coordinates_m: tuple[float, ...]
    centers_uv_m: tuple[tuple[float, float], ...]
    q_profile: tuple[float | None, ...]
    radius_profile_m: tuple[float | None, ...]
    helicity_profile_rad: tuple[float | None, ...]
    polarity_profile: tuple[int | None, ...]
    detections: tuple[TextureDetectionV1, ...]
    is_continuous: bool
    gap_slice_indices: tuple[int, ...]
    bloch_point_proven: bool  # Explicitly False: a gap across planar slices never proves a 3D Bloch point!
    tilt_slope_uv: tuple[float, float] | None
    tilt_angle_rad: float | None
    tilt_azimuth_rad: float | None
    bow_max_m: float | None
    bow_rms_m: float | None
    total_twist_rad: float | None
    twist_rate_rad_per_m: float | None
    quality: QualityCode
    reason_codes: tuple[QualityCode, ...]

    def to_dict(self) -> dict[str, Any]:
        return {
            "tube_id": self.tube_id,
            "object_id": self.object_id,
            "texture_class": self.texture_class,
            "slice_indices": list(self.slice_indices),
            "slice_coordinates_m": list(self.slice_coordinates_m),
            "centers_uv_m": [list(c) for c in self.centers_uv_m],
            "q_profile": list(self.q_profile),
            "radius_profile_m": list(self.radius_profile_m),
            "helicity_profile_rad": list(self.helicity_profile_rad),
            "polarity_profile": list(self.polarity_profile),
            "is_continuous": self.is_continuous,
            "gap_slice_indices": list(self.gap_slice_indices),
            "bloch_point_proven": self.bloch_point_proven,
            "tilt_slope_uv": list(self.tilt_slope_uv) if self.tilt_slope_uv is not None else None,
            "tilt_angle_rad": self.tilt_angle_rad,
            "tilt_azimuth_rad": self.tilt_azimuth_rad,
            "bow_max_m": self.bow_max_m,
            "bow_rms_m": self.bow_rms_m,
            "total_twist_rad": self.total_twist_rad,
            "twist_rate_rad_per_m": self.twist_rate_rad_per_m,
            "quality": self.quality,
            "reason_codes": list(self.reason_codes),
        }


@dataclass(frozen=True)
class DepthProfileResultV1:
    """Thickness-resolved planar charge profile and linked 3D tubes/vortex lines."""

    object_id: str
    slice_coordinates_m: tuple[float, ...]
    slice_weights_m: tuple[float, ...]
    slice_results: tuple[TextureFrameResultV1, ...]
    q_profile: tuple[float | None, ...]
    q_thickness_mean: float | None
    tubes: tuple[TextureDepthTubeV1, ...]
    quality: QualityCode
    reason_codes: tuple[QualityCode, ...]


def _require_scipy_assignment() -> Any:
    try:
        from scipy.optimize import linear_sum_assignment
    except ModuleNotFoundError as exc:
        raise ModuleNotFoundError(
            "3D depth tube linking requires SciPy; install fullmag[textures] (scipy>=1.10,<2)"
        ) from exc
    return linear_sum_assignment


def link_depth_tubes(
    slice_frames_or_results: Sequence[TextureFrameV1 | TextureFrameResultV1],
    *,
    slice_coordinates_m: Sequence[float] | None = None,
    slice_weights_m: Sequence[float] | None = None,
    config: TextureConfigV1 | None = None,
    max_lateral_step_m: float | None = None,
    allow_single_slice_gap: bool = True,
) -> DepthProfileResultV1:
    """Link planar detections across ``s`` (thickness) into 3D tubes/vortex lines and compute tilt/bow/twist."""
    if len(slice_frames_or_results) == 0:
        raise ValueError("slice_frames_or_results must be non-empty")

    cfg = config if config is not None else TextureConfigV1()
    slice_results: list[TextureFrameResultV1] = []
    coords_list: list[float] = []
    weights_list: list[float] = []
    first_support = None

    for idx, item in enumerate(slice_frames_or_results):
        if isinstance(item, TextureFrameV1):
            if first_support is None:
                first_support = item.support
            res = detect_textures(item, config=cfg)
            slice_results.append(res)
            s_val = (
                float(slice_coordinates_m[idx])
                if slice_coordinates_m is not None
                else float(item.support.slice_coordinate_m)
            )
            w_val = (
                float(slice_weights_m[idx])
                if slice_weights_m is not None
                else float(item.support.thickness_weight_m or 1.0)
            )
        else:
            slice_results.append(item)
            if slice_coordinates_m is None:
                raise ValueError("slice_coordinates_m is required when passing pre-computed TextureFrameResultV1")
            s_val = float(slice_coordinates_m[idx])
            w_val = float(slice_weights_m[idx]) if slice_weights_m is not None else 1.0
        coords_list.append(s_val)
        weights_list.append(w_val)

    # Sort slices monotonically by physical slice coordinate s
    order = sorted(range(len(coords_list)), key=lambda i: coords_list[i])
    sorted_coords = tuple(coords_list[i] for i in order)
    sorted_weights = tuple(weights_list[i] for i in order)
    sorted_results = tuple(slice_results[i] for i in order)
    obj_id = sorted_results[0].object_id
    q_prof = tuple(r.q_total for r in sorted_results)
    q_mean = fdm_weighted_mean(q_prof, sorted_weights)

    pdom = (
        PeriodicDomain2D.from_support(first_support)
        if first_support is not None
        else PeriodicDomain2D()
    )

    n_slices = len(sorted_results)
    # Single-layer state: thickness variables (tilt, bow, twist) are strictly unavailable!
    if n_slices == 1:
        tubes_1d: list[TextureDepthTubeV1] = []
        r0 = sorted_results[0]
        for rank, det in enumerate(r0.detections):
            if det.center_m is None:
                continue
            codes = merge_reason_codes(det.reason_codes, "insufficient_sampling")
            tubes_1d.append(
                TextureDepthTubeV1(
                    tube_id=deterministic_id("tub", obj_id, 0, rank, det.detection_id),
                    object_id=obj_id,
                    texture_class=det.texture_class,
                    slice_indices=(0,),
                    slice_coordinates_m=(sorted_coords[0],),
                    centers_uv_m=(det.center_m,),
                    q_profile=(det.q_local,),
                    radius_profile_m=(det.radius_m,),
                    helicity_profile_rad=(det.helicity_rad,),
                    polarity_profile=(det.polarity,),
                    detections=(det,),
                    is_continuous=True,
                    gap_slice_indices=(),
                    bloch_point_proven=False,
                    tilt_slope_uv=None,
                    tilt_angle_rad=None,
                    tilt_azimuth_rad=None,
                    bow_max_m=None,
                    bow_rms_m=None,
                    total_twist_rad=None,
                    twist_rate_rad_per_m=None,
                    quality=primary_quality(codes, default="insufficient_sampling"),
                    reason_codes=codes,
                )
            )
        p_codes = merge_reason_codes("insufficient_sampling", *(r.reason_codes for r in sorted_results))
        return DepthProfileResultV1(
            object_id=obj_id,
            slice_coordinates_m=sorted_coords,
            slice_weights_m=sorted_weights,
            slice_results=sorted_results,
            q_profile=q_prof,
            q_thickness_mean=q_mean,
            tubes=tuple(tubes_1d),
            quality=primary_quality(p_codes, default="insufficient_sampling"),
            reason_codes=p_codes,
        )

    linear_sum_assignment = _require_scipy_assignment()

    # Active tube state during z-sweep:
    # [slice_indices, unwrapped_centers, detections, last_wrapped_center, last_shift]
    active_tubes: list[dict[str, Any]] = []
    finished_tubes: list[dict[str, Any]] = []
    max_gap = 1 if allow_single_slice_gap else 0

    for k in range(n_slices):
        res_k = sorted_results[k]
        valid_dets = [d for d in res_k.detections if d.center_m is not None]

        # Retire tubes whose slice gap exceeded max_gap
        still_active: list[dict[str, Any]] = []
        for tb in active_tubes:
            if k - tb["slice_indices"][-1] - 1 > max_gap:
                finished_tubes.append(tb)
            else:
                still_active.append(tb)
        active_tubes = still_active

        if not active_tubes:
            for d in valid_dets:
                assert d.center_m is not None
                active_tubes.append(
                    {
                        "slice_indices": [k],
                        "centers_unwrapped": [d.center_m],
                        "detections": [d],
                        "last_wrapped": d.center_m,
                        "image_shift": (0, 0),
                    }
                )
            continue

        if not valid_dets:
            continue

        n_t = len(active_tubes)
        n_d = len(valid_dets)
        big_cost = 1.0e9
        cost = np.full((n_t + n_d, n_d + n_t), big_cost, dtype=np.float64)
        for i in range(n_t):
            cost[i, n_d + i] = 1.0
        for j in range(n_d):
            cost[n_t + j, j] = 1.0
        cost[n_t:, n_d:] = 0.0

        disp_cache: dict[tuple[int, int], tuple[tuple[float, float], tuple[int, int]]] = {}
        for i, tb in enumerate(active_tubes):
            last_d: TextureDetectionV1 = tb["detections"][-1]
            r_ref = last_d.radius_m or (first_support.characteristic_cell_size_m * 4.0 if first_support else 20e-9)
            gate = (
                max_lateral_step_m
                if max_lateral_step_m is not None
                else max(4.0 * r_ref, 30.0e-9)
            )
            for j, det in enumerate(valid_dets):
                assert det.center_m is not None
                if det.object_id != last_d.object_id:
                    continue
                # Polarity / topological charge sign compatibility along continuous tube
                if (
                    det.polarity is not None
                    and last_d.polarity is not None
                    and det.polarity != last_d.polarity
                ):
                    continue
                if (
                    det.q_local is not None
                    and last_d.q_local is not None
                    and abs(det.q_local) > 0.2
                    and abs(last_d.q_local) > 0.2
                    and det.q_local * last_d.q_local < 0.0
                ):
                    continue
                disp = pdom.minimum_image_displacement(tb["last_wrapped"], det.center_m)
                if disp.is_half_period_ambiguous or disp.distance_m > gate:
                    continue
                c_val = disp.distance_m / max(gate, 1.0e-15)
                cost[i, j] = c_val
                disp_cache[(i, j)] = (disp.delta_uv_m, disp.delta_image_shift)

        rows, cols = linear_sum_assignment(cost)
        matched_dets: set[int] = set()
        for r_i, c_j in zip(rows, cols):
            if r_i < n_t and c_j < n_d and cost[r_i, c_j] < 1.0:
                tb = active_tubes[r_i]
                det = valid_dets[c_j]
                assert det.center_m is not None
                delta_uv, d_shift = disp_cache[(r_i, c_j)]
                prev_unw = tb["centers_unwrapped"][-1]
                new_unw = (prev_unw[0] + delta_uv[0], prev_unw[1] + delta_uv[1])
                tb["slice_indices"].append(k)
                tb["centers_unwrapped"].append(new_unw)
                tb["detections"].append(det)
                tb["last_wrapped"] = det.center_m
                tb["image_shift"] = (tb["image_shift"][0] + d_shift[0], tb["image_shift"][1] + d_shift[1])
                matched_dets.add(c_j)

        for j, det in enumerate(valid_dets):
            if j not in matched_dets:
                assert det.center_m is not None
                active_tubes.append(
                    {
                        "slice_indices": [k],
                        "centers_unwrapped": [det.center_m],
                        "detections": [det],
                        "last_wrapped": det.center_m,
                        "image_shift": (0, 0),
                    }
                )

    all_raw_tubes = finished_tubes + active_tubes
    all_raw_tubes.sort(
        key=lambda tb: (
            tb["slice_indices"][0],
            round(tb["centers_unwrapped"][0][0], 15),
            round(tb["centers_unwrapped"][0][1], 15),
        )
    )

    tubes_out: list[TextureDepthTubeV1] = []
    for rank, tb in enumerate(all_raw_tubes):
        s_indices = tuple(int(i) for i in tb["slice_indices"])
        s_coords = tuple(sorted_coords[i] for i in s_indices)
        centers = tuple((float(c[0]), float(c[1])) for c in tb["centers_unwrapped"])
        dets: tuple[TextureDetectionV1, ...] = tuple(tb["detections"])

        full_span = range(0, n_slices)
        present_set = set(s_indices)
        gap_indices = tuple(i for i in full_span if i not in present_set)
        is_cont = len(gap_indices) == 0 and len(s_indices) == n_slices

        rcodes_list: list[QualityCode] = []
        for d in dets:
            rcodes_list.extend(d.reason_codes)

        if len(s_indices) >= 2 and (s_coords[-1] - s_coords[0]) > 1.0e-18:
            s_arr = np.asarray(s_coords, dtype=np.float64)
            u_arr = np.asarray([c[0] for c in centers], dtype=np.float64)
            v_arr = np.asarray([c[1] for c in centers], dtype=np.float64)
            s_mean = float(np.mean(s_arr))
            ds = s_arr - s_mean
            denom = float(np.sum(ds * ds))
            du_ds = float(np.sum(ds * (u_arr - float(np.mean(u_arr)))) / denom)
            dv_ds = float(np.sum(ds * (v_arr - float(np.mean(v_arr)))) / denom)
            tilt_slope: tuple[float, float] | None = (du_ds, dv_ds)
            tilt_ang: float | None = float(math.atan(math.hypot(du_ds, dv_ds)))
            tilt_az: float | None = float(math.atan2(dv_ds, du_ds))

            # Bow: lateral deviation from end-to-end chord connecting bottom slice to top slice
            span = s_arr[-1] - s_arr[0]
            frac = (s_arr - s_arr[0]) / span
            u_chord = u_arr[0] + frac * (u_arr[-1] - u_arr[0])
            v_chord = v_arr[0] + frac * (v_arr[-1] - v_arr[0])
            lat_dev = np.hypot(u_arr - u_chord, v_arr - v_chord)
            bow_max: float | None = float(np.max(lat_dev))
            bow_rms: float | None = float(math.sqrt(float(np.mean(lat_dev * lat_dev))))

            # Twist: unwrapped helicity profile across thickness
            valid_hel = [
                (s_coords[m], dets[m].helicity_rad)
                for m in range(len(dets))
                if dets[m].helicity_rad is not None
            ]
            if len(valid_hel) >= 2:
                sh_arr = np.asarray([p[0] for p in valid_hel], dtype=np.float64)
                gh_arr = np.unwrap(np.asarray([float(p[1]) for p in valid_hel], dtype=np.float64))
                tot_twist: float | None = float(gh_arr[-1] - gh_arr[0])
                sh_ds = sh_arr - float(np.mean(sh_arr))
                sh_den = float(np.sum(sh_ds * sh_ds))
                twist_rate: float | None = (
                    float(np.sum(sh_ds * (gh_arr - float(np.mean(gh_arr)))) / sh_den)
                    if sh_den > 1.0e-36
                    else 0.0
                )
            else:
                tot_twist = None
                twist_rate = None
        else:
            rcodes_list.append("insufficient_sampling")
            tilt_slope = None
            tilt_ang = None
            tilt_az = None
            bow_max = None
            bow_rms = None
            tot_twist = None
            twist_rate = None

        merged_codes = merge_reason_codes(rcodes_list)
        tubes_out.append(
            TextureDepthTubeV1(
                tube_id=deterministic_id("tub", obj_id, s_indices[0], rank, dets[0].detection_id),
                object_id=obj_id,
                texture_class=dets[0].texture_class,
                slice_indices=s_indices,
                slice_coordinates_m=s_coords,
                centers_uv_m=centers,
                q_profile=tuple(d.q_local for d in dets),
                radius_profile_m=tuple(d.radius_m for d in dets),
                helicity_profile_rad=tuple(d.helicity_rad for d in dets),
                polarity_profile=tuple(d.polarity for d in dets),
                detections=dets,
                is_continuous=is_cont,
                gap_slice_indices=gap_indices,
                bloch_point_proven=False,
                tilt_slope_uv=tilt_slope,
                tilt_angle_rad=tilt_ang,
                tilt_azimuth_rad=tilt_az,
                bow_max_m=bow_max,
                bow_rms_m=bow_rms,
                total_twist_rad=tot_twist,
                twist_rate_rad_per_m=twist_rate,
                quality=primary_quality(merged_codes, default="ok"),
                reason_codes=merged_codes,
            )
        )

    prof_codes = merge_reason_codes(*(r.reason_codes for r in sorted_results))
    return DepthProfileResultV1(
        object_id=obj_id,
        slice_coordinates_m=sorted_coords,
        slice_weights_m=sorted_weights,
        slice_results=sorted_results,
        q_profile=q_prof,
        q_thickness_mean=q_mean,
        tubes=tuple(tubes_out),
        quality=primary_quality(prof_codes, default="ok"),
        reason_codes=prof_codes,
    )
