"""Single-frame magnetic texture detection, invariant measurement, and bimeron/skyrmionium classification."""

from __future__ import annotations

from dataclasses import dataclass, replace
import math
from typing import Any

import numpy as np
from numpy.typing import NDArray

from .models import (
    QualityCode,
    TextureClass,
    TextureConfigV1,
    TextureDetectionV1,
    TextureFrameResultV1,
    TextureFrameV1,
    TextureSupportV1,
    deterministic_id,
    merge_reason_codes,
    primary_quality,
)
from .morphology import (
    RegionMorphologyResult,
    compute_region_morphology,
    estimate_wall_width_m,
    fit_vortex_core_subpixel,
)
from .segmentation import (
    BackgroundEstimate,
    SegmentedCoreBasin,
    segment_texture_basins,
)
from .support import (
    SupportTriangulation,
    UnsupportedGeometryError,
    build_fdm_support_triangulation,
    build_fem_support_triangulation,
)
from .periodic import PeriodicDomain2D
from .topology import (
    compute_oriented_charge,
    evaluate_loop_winding_and_helicity,
    normalize_unit_vectors,
    project_world_vectors_to_uvn,
    qualify_boundary_magnetization,
)


class _FdmGeometryCache:
    """One qualified mesh per tracker. Never retain a frame or magnetic field."""

    def __init__(self) -> None:
        self._entry: tuple[str, dict[str, Any], SupportTriangulation] | None = None

    def resolve(self, support: TextureSupportV1) -> SupportTriangulation:
        # Hash the actual mask even if the caller reused a support instance or
        # supplied a stale frame fingerprint. Metadata also includes all axes.
        fingerprint = support.space_fingerprint()
        metadata = support.to_dict()
        previous = self._entry
        if previous is not None and previous[0] == fingerprint and previous[1] == metadata:
            return replace(previous[2], support=support)
        self._entry = None
        mesh = build_fdm_support_triangulation(support)
        self._entry = (fingerprint, metadata, mesh)
        return mesh


def _triangulation_from_frame(
    frame: TextureFrameV1, geometry: _FdmGeometryCache | None = None,
) -> tuple[SupportTriangulation, NDArray[np.float64], NDArray[np.bool_] | None]:
    """Extract ``(triangulation, vertex_samples_world, active_vertex_mask)`` from an FDM or FEM frame."""
    sup = frame.support
    if sup.quality == "unsupported_geometry" or frame.magnetization is None:
        raise UnsupportedGeometryError(
            f"Frame {frame.frame_id} has unsupported geometry or missing magnetization"
        )
    mag = np.asarray(frame.magnetization, dtype=np.float64)

    if sup.discretization == "fdm":
        if sup.grid_shape_uv is None:
            raise UnsupportedGeometryError("FDM support missing grid_shape_uv")
        nu, nv = sup.grid_shape_uv
        if mag.shape == (nv, nu, 3):
            samples = mag.reshape((nv * nu, 3))
        elif mag.shape == (nv * nu, 3):
            samples = mag
        else:
            raise UnsupportedGeometryError(
                f"FDM magnetization shape {mag.shape} does not match (nv, nu, 3)={(nv, nu, 3)}"
            )
        triang = geometry.resolve(sup) if geometry is not None else build_fdm_support_triangulation(sup)
        act_mask = sup.active_mask.ravel() if sup.active_mask is not None else None
        return triang, samples, act_mask

    if sup.discretization == "fem_p1":
        if sup.vertices_uv_m is None or sup.triangles is None:
            raise UnsupportedGeometryError("FEM P1 support missing cut vertices or triangles")
        verts_uv = np.asarray(sup.vertices_uv_m, dtype=np.float64)
        verts_xyz = (
            np.asarray(sup.vertices_xyz_m, dtype=np.float64)
            if sup.vertices_xyz_m is not None
            else np.column_stack([sup.uv_to_xyz(float(u), float(v)) for u, v in verts_uv]).T
        )
        tris = np.asarray(sup.triangles, dtype=np.int64)
        if mag.shape != (len(verts_uv), 3):
            raise UnsupportedGeometryError(
                f"FEM P1 cut magnetization shape {mag.shape} does not match ({len(verts_uv)}, 3)"
            )
        triang = build_fem_support_triangulation(sup, mag)
        return triang, mag, None

    raise UnsupportedGeometryError(f"Unsupported discretization: {sup.discretization!r}")


def _gather_unwrapped_basin_vertices(
    basin: SegmentedCoreBasin,
    triangulation: SupportTriangulation,
    unit_m_uvn: NDArray[np.float64],
) -> tuple[NDArray[np.float64], NDArray[np.float64]]:
    """Collect unique seam-unwrapped vertex positions and ``m_n`` values across a basin."""
    tris = triangulation.triangles[basin.basin_triangle_indices]  # (M, 3)
    corners = basin.unwrapped_basin_corners_uv_m  # (M, 3, 2)
    # When each vertex has exactly one local coordinate, the quantized
    # coordinate in the key cannot distinguish any copies of the same ID.
    # Preserve first occurrence order, as in the general seam-aware path.
    if not triangulation.periodic_domain.is_periodic:
        flat_ids = tris.reshape(-1)
        if np.array_equal(corners, triangulation.vertices_uv_m[tris]):
            _, first = np.unique(flat_ids, return_index=True)
            first.sort()
            return corners.reshape(-1, 2)[first], unit_m_uvn[flat_ids[first], 2]
    seen: dict[tuple[int, int, int], int] = {}
    uv_list: list[tuple[float, float]] = []
    mn_list: list[float] = []
    shifts = basin.basin_triangle_shifts
    for k in range(len(tris)):
        s0, s1 = int(shifts[k, 0]), int(shifts[k, 1])
        for c in range(3):
            v_id = int(tris[k, c])
            # Key by (v_id, quantized_u, quantized_v) so seam-wrapped copies at distinct unwrapped spots stay distinct
            pt = (float(corners[k, c, 0]), float(corners[k, c, 1]))
            key = (v_id, int(round(pt[0] * 1e15)), int(round(pt[1] * 1e15)))
            if key not in seen:
                seen[key] = len(uv_list)
                uv_list.append(pt)
                mn_list.append(float(unit_m_uvn[v_id, 2]))
            _ = s0, s1
    return np.asarray(uv_list, dtype=np.float64), np.asarray(mn_list, dtype=np.float64)


@dataclass
class _PreliminaryCoreCandidate:
    basin: SegmentedCoreBasin
    q_local: float
    signed_moment_center_unwrapped: tuple[float, float] | None
    morph: RegionMorphologyResult
    subpixel_center_unwrapped: tuple[float, float] | None
    winding: int | None
    helicity_rad: float | None
    circulation: int | None
    winding_stable: bool
    under_resolved: bool
    wall_width_m: float | None
    wall_width_method: str | None


def _classify_skyrmion_helicity(helicity_rad: float | None) -> tuple[TextureClass, int | None]:
    if helicity_rad is None:
        return "skyrmion", None
    abs_h = abs(helicity_rad)
    # Distance to {0, pi} (Neel)
    d_neel = min(abs_h, abs(math.pi - abs_h))
    # Distance to pi/2 (Bloch)
    d_bloch = abs(abs_h - 0.5 * math.pi)
    if d_neel <= math.pi / 5.0:
        return "neel_skyrmion", 0
    if d_bloch <= math.pi / 5.0:
        return "bloch_skyrmion", (1 if helicity_rad > 0.0 else -1)
    return "skyrmion", (1 if helicity_rad > 0.0 else -1)


def _qualify_core_candidates(candidates, config):
    """Select finite-charge basins, with deterministic ties at the core limit."""
    accepted, rejected = [], []
    for basin, charge in candidates:
        if charge is None or not math.isfinite(charge):
            rejected.append((basin, charge))
        elif basin.peak_abs_mn < config.min_core_abs_mn or abs(charge) < config.min_local_charge:
            rejected.append((basin, charge))
        else:
            accepted.append((basin, charge))
    if config.max_cores is not None and len(accepted) > config.max_cores:
        accepted.sort(key=lambda item: (-abs(item[1]), item[0].peak_uv_m))
        rejected.extend(accepted[config.max_cores:])
        accepted = accepted[:config.max_cores]
    return accepted, rejected


def detect_textures(
    frame: TextureFrameV1,
    *,
    config: TextureConfigV1 | None = None,
) -> TextureFrameResultV1:
    """Detect, segment, and classify magnetic textures in a single planar/section ``TextureFrameV1``."""
    return _detect_textures(frame, config=config, geometry=None)


def _detect_textures(
    frame: TextureFrameV1, *, config: TextureConfigV1 | None, geometry: _FdmGeometryCache | None,
) -> TextureFrameResultV1:
    cfg = config if config is not None else TextureConfigV1()

    if "missing_frame" in frame.reason_codes or frame.quality == "missing_frame":
        return TextureFrameResultV1(
            frame_id=frame.frame_id,
            sequence=frame.sequence,
            time_s=frame.source_time_s,
            time_kind=frame.time_kind,
            object_id=frame.support.object_id,
            scene_class="invalid",
            q_total=None,
            q_assigned=None,
            q_unassigned_residual=None,
            total_area_m2=0.0,
            assigned_area_m2=0.0,
            unassigned_area_m2=0.0,
            detections=(),
            energy_J=frame.energy_J,
            quality="missing_frame",
            reason_codes=("missing_frame",),
        )

    try:
        triang, raw_samples, act_v_mask = _triangulation_from_frame(frame, geometry)
    except UnsupportedGeometryError:
        codes = merge_reason_codes(frame.reason_codes, "unsupported_geometry")
        return TextureFrameResultV1(
            frame_id=frame.frame_id,
            sequence=frame.sequence,
            time_s=frame.source_time_s,
            time_kind=frame.time_kind,
            object_id=frame.support.object_id,
            scene_class="invalid",
            q_total=None,
            q_assigned=None,
            q_unassigned_residual=None,
            total_area_m2=0.0,
            assigned_area_m2=0.0,
            unassigned_area_m2=0.0,
            detections=(),
            energy_J=frame.energy_J,
            quality=primary_quality(codes, default="unsupported_geometry"),
            reason_codes=codes,
        )

    charge_res = compute_oriented_charge(
        raw_samples,
        triang.triangles,
        strict=False,
        active_vertex_mask=act_v_mask,
    )
    total_area = float(np.sum(triang.triangle_areas_m2))

    # Strict invalid check: any invalid active vertex or antipodal/exceptional spherical triangle
    if charge_res.charge is None:
        codes = merge_reason_codes(frame.reason_codes, "not_identifiable")
        return TextureFrameResultV1(
            frame_id=frame.frame_id,
            sequence=frame.sequence,
            time_s=frame.source_time_s,
            time_kind=frame.time_kind,
            object_id=frame.support.object_id,
            scene_class="invalid",
            q_total=None,
            q_assigned=None,
            q_unassigned_residual=None,
            total_area_m2=total_area,
            assigned_area_m2=0.0,
            unassigned_area_m2=total_area,
            detections=(),
            triangle_charges=charge_res.triangle_charges,
            energy_J=frame.energy_J,
            quality=primary_quality(codes, default="not_identifiable"),
            reason_codes=codes,
        )

    unit_world, valid_v = normalize_unit_vectors(raw_samples)
    unit_uvn = project_world_vectors_to_uvn(unit_world, triang.support)
    bnd_qual = qualify_boundary_magnetization(triang, unit_uvn, valid_v)

    partition = segment_texture_basins(
        triangulation=triang,
        unit_m_uvn=unit_uvn,
        triangle_charges=charge_res.triangle_charges,
        q_total=charge_res.charge,
        boundary_qual=bnd_qual,
        config=cfg,
    )

    frame_base_codes: list[QualityCode] = list(frame.reason_codes)
    if charge_res.quality.under_resolved:
        frame_base_codes.append("under_resolved")

    if partition.background.regime == "uniform" or len(partition.basins) == 0:
        codes = merge_reason_codes(frame_base_codes)
        return TextureFrameResultV1(
            frame_id=frame.frame_id,
            sequence=frame.sequence,
            time_s=frame.source_time_s,
            time_kind=frame.time_kind,
            object_id=frame.support.object_id,
            scene_class="uniform",
            q_total=charge_res.charge,
            q_assigned=0.0,
            q_unassigned_residual=charge_res.charge,
            total_area_m2=partition.total_area_m2,
            assigned_area_m2=0.0,
            unassigned_area_m2=partition.total_area_m2,
            detections=(),
            triangle_charges=charge_res.triangle_charges,
            energy_J=frame.energy_J,
            quality=primary_quality(codes, default="ok"),
            reason_codes=codes,
        )

    h = triang.support.characteristic_cell_size_m
    pdom = triang.periodic_domain
    bg = partition.background
    tris_all = triang.triangles
    v_mn = unit_uvn[:, 2]

    # Apply authored core limits before pairing and assigning track identities.
    candidates, rejected = _qualify_core_candidates((
        (basin, math.fsum(float(v) for v in charge_res.triangle_charges[basin.basin_triangle_indices]))
        for basin in partition.basins
    ), cfg)

    # Measure every retained segmented basin.
    prelims: list[_PreliminaryCoreCandidate] = []
    for basin, q_loc in candidates:
        b_idx = basin.basin_triangle_indices
        b_dq = charge_res.triangle_charges[b_idx]
        b_under_res = bool(np.any(charge_res.triangle_under_resolved[b_idx]))

        # Signed charge moment center R_i = sum(dQ_k * r_k) / Q_i in seam-unwrapped frame
        if not b_under_res and abs(q_loc) >= cfg.min_abs_charge_moment:
            cents = basin.unwrapped_basin_centroids_uv_m
            ru = math.fsum(float(dq * u) for dq, u in zip(b_dq, cents[:, 0])) / q_loc
            rv = math.fsum(float(dq * v) for dq, v in zip(b_dq, cents[:, 1])) / q_loc
            moment_center: tuple[float, float] | None = (ru, rv)
        else:
            moment_center = None

        b_tris_verts = tris_all[b_idx]  # (M, 3)
        b_on_bnd = triang.boundary_triangle_mask[b_idx]

        if bg.regime == "out_of_plane":
            B = bg.normal_sign
            scalar_f = -float(B) * v_mn[b_tris_verts] - cfg.contour_level_mn
        else:
            # Half-maximum contour for vortex / meron core
            half_level = 0.5 * basin.peak_abs_mn
            scalar_f = float(basin.core_polarity) * v_mn[b_tris_verts] - half_level

        morph = compute_region_morphology(
            triangle_indices=b_idx,
            unwrapped_triangle_corners_uv_m=basin.unwrapped_basin_corners_uv_m,
            triangle_vertex_scalar=scalar_f,
            triangle_on_boundary=b_on_bnd,
            characteristic_h_m=h,
        )

        unw_v_uv, unw_v_mn = _gather_unwrapped_basin_vertices(basin, triang, unit_uvn)

        if bg.regime == "in_plane":
            sub_center: tuple[float, float] | None = fit_vortex_core_subpixel(
                peak_uv_m=basin.peak_uv_m,
                polarity=basin.core_polarity,
                vertex_uv_m=unw_v_uv,
                vertex_mn=unw_v_mn,
                characteristic_h_m=h,
                weight_power=cfg.vortex_weight_power,
            )
            probe_center = sub_center
            loop_r = max(2.2 * h, 1.5 * morph.equivalent_radius_m)
        else:
            sub_center = None
            probe_center = (
                basin.peak_uv_m
                if basin.is_ring_candidate
                else (moment_center or morph.centroid_uv_m or basin.peak_uv_m)
            )
            loop_r = max(2.0 * h, morph.equivalent_radius_m if morph.equivalent_radius_m > 0 else 2.5 * h)

        w_res = evaluate_loop_winding_and_helicity(
            probe_center,
            loop_r,
            triangulation=triang,
            unit_m_uvn=unit_uvn,
        )

        if bg.regime == "out_of_plane" and morph.equivalent_radius_m > 0.0:
            w_width, w_method = estimate_wall_width_m(
                center_uv_m=probe_center,
                contour_radius_m=morph.equivalent_radius_m,
                vertex_uv_m=unw_v_uv,
                vertex_mn=unw_v_mn,
                characteristic_h_m=h,
            )
        else:
            w_width, w_method = None, None

        prelims.append(
            _PreliminaryCoreCandidate(
                basin=basin,
                q_local=q_loc,
                signed_moment_center_unwrapped=moment_center,
                morph=morph,
                subpixel_center_unwrapped=sub_center,
                winding=w_res.winding,
                helicity_rad=w_res.helicity_rad,
                circulation=w_res.circulation,
                winding_stable=w_res.is_stable_across_radii,
                under_resolved=b_under_res,
                wall_width_m=w_width,
                wall_width_method=w_method,
            )
        )

    # Check for bimeron pairing in uniform in-plane background!
    paired_indices: set[int] = set()
    raw_detections: list[TextureDetectionV1] = []

    if bg.regime == "in_plane" and bg.in_plane_coherence >= 0.55 and len(prelims) >= 2:
        # Candidate opposite-polarity, opposite-winding, same-charge-sign meron pairs
        pair_candidates: list[tuple[float, int, int]] = []
        for i in range(len(prelims)):
            ci = prelims[i]
            pi_uv = ci.subpixel_center_unwrapped or ci.basin.peak_uv_m
            pi_wrapped, _ = pdom.wrap_point(pi_uv)
            for j in range(i + 1, len(prelims)):
                cj = prelims[j]
                if ci.basin.core_polarity == cj.basin.core_polarity:
                    continue
                if ci.q_local * cj.q_local <= 0.0:
                    continue
                q_pair = ci.q_local + cj.q_local
                if not (0.60 <= abs(q_pair) <= 1.40):
                    continue
                if (
                    ci.winding is not None
                    and cj.winding is not None
                    and ci.winding == cj.winding
                ):
                    continue
                pj_uv = cj.subpixel_center_unwrapped or cj.basin.peak_uv_m
                pj_wrapped, _ = pdom.wrap_point(pj_uv)
                disp = pdom.minimum_image_displacement(pi_wrapped, pj_wrapped)
                r_char = max(ci.morph.equivalent_radius_m, cj.morph.equivalent_radius_m, 2.0 * h)
                max_pair_d = (
                    cfg.bimeron_pair_max_distance_m
                    if cfg.bimeron_pair_max_distance_m is not None
                    else max(12.0 * r_char, 16.0 * h)
                )
                if disp.distance_m <= max_pair_d and not disp.is_half_period_ambiguous:
                    pair_candidates.append((disp.distance_m, i, j))

        pair_candidates.sort(key=lambda item: item[0])
        for _dist, i, j in pair_candidates:
            if i in paired_indices or j in paired_indices:
                continue
            paired_indices.add(i)
            paired_indices.add(j)
            ci, cj = prelims[i], prelims[j]

            # Order lobes as (negative polarity lobe, positive polarity lobe) so dipole axis points -P -> +P
            c_neg, c_pos = (ci, cj) if ci.basin.core_polarity < 0 else (cj, ci)
            p_neg_w, _ = pdom.wrap_point(c_neg.subpixel_center_unwrapped or c_neg.basin.peak_uv_m)
            p_pos_w, _ = pdom.wrap_point(c_pos.subpixel_center_unwrapped or c_pos.basin.peak_uv_m)
            disp_np = pdom.minimum_image_displacement(p_neg_w, p_pos_w)
            p_pos_unw = (p_neg_w[0] + disp_np.delta_uv_m[0], p_neg_w[1] + disp_np.delta_uv_m[1])
            axis_angle = math.atan2(disp_np.delta_uv_m[1], disp_np.delta_uv_m[0])

            q_pair = c_neg.q_local + c_pos.q_local
            under_res_pair = c_neg.under_resolved or c_pos.under_resolved
            # Signed charge moment center of combined bimeron in unwrapped frame around p_neg_w
            c_neg_m = c_neg.signed_moment_center_unwrapped or p_neg_w
            c_pos_m = c_pos.signed_moment_center_unwrapped or p_pos_unw
            c_neg_mw, _ = pdom.wrap_point(c_neg_m)
            c_pos_mw, _ = pdom.wrap_point(c_pos_m)
            disp_m = pdom.minimum_image_displacement(c_neg_mw, c_pos_mw)
            c_pos_m_unw = (c_neg_mw[0] + disp_m.delta_uv_m[0], c_neg_mw[1] + disp_m.delta_uv_m[1])

            if not under_res_pair and abs(q_pair) >= cfg.min_abs_charge_moment:
                bu = (c_neg.q_local * c_neg_mw[0] + c_pos.q_local * c_pos_m_unw[0]) / q_pair
                bv = (c_neg.q_local * c_neg_mw[1] + c_pos.q_local * c_pos_m_unw[1]) / q_pair
                b_center, _ = pdom.wrap_point((bu, bv))
                c_method = "bimeron_charge_moment"
            else:
                b_center = None
                c_method = "none"

            comb_area = c_neg.morph.area_m2 + c_pos.morph.area_m2
            comb_req = math.sqrt(comb_area / math.pi) if comb_area > 0.0 else None
            lobe_sep = disp_np.distance_m
            minor_r = 0.5 * (c_neg.morph.equivalent_radius_m + c_pos.morph.equivalent_radius_m)
            major_r = 0.5 * lobe_sep + minor_r

            rcodes_b: list[QualityCode] = []
            if under_res_pair:
                rcodes_b.append("under_resolved")
            if c_neg.morph.is_clipped or c_pos.morph.is_clipped:
                rcodes_b.append("edge_clipped")
            merged_rc = merge_reason_codes(rcodes_b)
            qual_b = primary_quality(merged_rc, default="ok")

            subcomps = (
                {
                    "role": "meron_negative_polarity",
                    "polarity": -1,
                    "winding": c_neg.winding,
                    "q_local": c_neg.q_local,
                    "center_m": list(p_neg_w),
                },
                {
                    "role": "meron_positive_polarity",
                    "polarity": 1,
                    "winding": c_pos.winding,
                    "q_local": c_pos.q_local,
                    "center_m": list(p_pos_w),
                },
            )
            sig = 0.25 * h
            raw_detections.append(
                TextureDetectionV1(
                    detection_id="pending",
                    frame_id=frame.frame_id,
                    object_id=frame.support.object_id,
                    texture_class="bimeron",
                    center_m=b_center,
                    center_xyz_m=(
                        frame.support.uv_to_xyz(b_center[0], b_center[1])
                        if b_center is not None
                        else None
                    ),
                    center_method=c_method,  # type: ignore[arg-type]
                    contour_center_m=pdom.wrap_point(
                        (0.5 * (p_neg_w[0] + p_pos_unw[0]), 0.5 * (p_neg_w[1] + p_pos_unw[1]))
                    )[0],
                    q_local=q_pair,
                    winding=c_pos.winding if c_pos.winding is not None else 1,
                    polarity=0,
                    circulation=None,
                    helicity_rad=c_pos.helicity_rad,
                    area_m2=comb_area,
                    radius_m=comb_req,
                    axes_m=(major_r, minor_r) if not (c_neg.morph.is_clipped or c_pos.morph.is_clipped) else None,
                    orientation_rad=axis_angle,
                    contour_uv_m=(
                        c_pos.morph.outer_contour.points_uv_m
                        if c_pos.morph.outer_contour is not None
                        else None
                    ),
                    component_count=2,
                    subcomponents=subcomps,
                    center_uncertainty_m=(sig, sig) if b_center is not None else None,
                    center_covariance_m2=((sig * sig, 0.0), (0.0, sig * sig)) if b_center is not None else None,
                    confidence=0.5 if merged_rc else 0.95,
                    topology_quality="under_resolved" if under_res_pair else "ok",
                    fit_quality="edge_clipped" if "edge_clipped" in merged_rc else "ok",
                    quality=qual_b,
                    reason_codes=merged_rc,
                )
            )

    # Classify remaining individual basins
    scene_has_stripe = False
    for idx, cand in enumerate(prelims):
        if idx in paired_indices:
            continue
        basin = cand.basin
        morph = cand.morph
        rcodes: list[QualityCode] = []
        if cand.under_resolved:
            rcodes.append("under_resolved")
        if basin.is_ambiguous_split:
            rcodes.append("ambiguous")
        if morph.is_clipped:
            rcodes.append("edge_clipped")

        wrapped_contour_c = (
            pdom.wrap_point(morph.centroid_uv_m)[0]
            if morph.centroid_uv_m is not None
            else None
        )
        wrapped_moment_c = (
            pdom.wrap_point(cand.signed_moment_center_unwrapped)[0]
            if cand.signed_moment_center_unwrapped is not None
            else None
        )
        wrapped_sub_c = (
            pdom.wrap_point(cand.subpixel_center_unwrapped)[0]
            if cand.subpixel_center_unwrapped is not None
            else None
        )

        # 1. Skyrmionium (concentric ring with inner & outer m_n=0 contours and Q ~= 0)
        if (
            bg.regime == "out_of_plane"
            and basin.is_ring_candidate
            and morph.inner_contour is not None
            and morph.outer_contour is not None
            and abs(cand.q_local) < 0.25
        ):
            ring_c, _ = pdom.wrap_point(basin.peak_uv_m)
            outer_area = abs(morph.outer_contour.signed_shoelace_area_m2)
            inner_area = abs(morph.inner_contour.signed_shoelace_area_m2)
            r_outer = math.sqrt(outer_area / math.pi) if outer_area > 0.0 else morph.equivalent_radius_m
            r_inner = math.sqrt(inner_area / math.pi) if inner_area > 0.0 else 0.0
            w_ring = evaluate_loop_winding_and_helicity(
                basin.peak_uv_m,
                r_outer,
                triangulation=triang,
                unit_m_uvn=unit_uvn,
            )
            codes_skm = merge_reason_codes(rcodes)
            sig = 0.25 * h
            raw_detections.append(
                TextureDetectionV1(
                    detection_id="pending",
                    frame_id=frame.frame_id,
                    object_id=frame.support.object_id,
                    texture_class="skyrmionium",
                    center_m=ring_c if not cand.under_resolved else None,
                    center_xyz_m=(
                        frame.support.uv_to_xyz(ring_c[0], ring_c[1])
                        if not cand.under_resolved
                        else None
                    ),
                    center_method="skyrmionium_ring_center" if not cand.under_resolved else "none",
                    contour_center_m=wrapped_contour_c,
                    q_local=cand.q_local,
                    winding=w_ring.winding if w_ring.winding is not None else 1,
                    polarity=basin.core_polarity,
                    circulation=w_ring.circulation,
                    helicity_rad=w_ring.helicity_rad,
                    area_m2=morph.area_m2,
                    radius_m=r_outer,
                    axes_m=morph.semi_axes_m,
                    orientation_rad=morph.orientation_rad,
                    perimeter_m=morph.perimeter_m,
                    circularity=morph.circularity,
                    wall_width_m=cand.wall_width_m,
                    wall_width_method=cand.wall_width_method,
                    contour_uv_m=morph.outer_contour.points_uv_m,
                    inner_contour_uv_m=morph.inner_contour.points_uv_m,
                    component_count=1,
                    subcomponents=(
                        {"role": "inner_core", "radius_m": r_inner},
                        {"role": "outer_wall", "radius_m": r_outer},
                    ),
                    center_uncertainty_m=(sig, sig),
                    center_covariance_m2=((sig * sig, 0.0), (0.0, sig * sig)),
                    confidence=0.95 if not codes_skm else 0.6,
                    topology_quality="under_resolved" if cand.under_resolved else "ok",
                    fit_quality="edge_clipped" if morph.is_clipped else "ok",
                    quality=primary_quality(codes_skm, default="ok"),
                    reason_codes=codes_skm,
                )
            )
            continue

        # 2. Stripe domain (boundary-clipped band with |Q| ~= 0 and no closed winding)
        if (
            bg.regime == "out_of_plane"
            and morph.is_clipped
            and abs(cand.q_local) < 0.25
            and (cand.winding is None or cand.winding == 0)
        ):
            scene_has_stripe = True
            codes_str = merge_reason_codes(rcodes, "edge_clipped", "not_identifiable")
            raw_detections.append(
                TextureDetectionV1(
                    detection_id="pending",
                    frame_id=frame.frame_id,
                    object_id=frame.support.object_id,
                    texture_class="stripe",
                    center_m=None,
                    center_xyz_m=None,
                    center_method="none",
                    contour_center_m=wrapped_contour_c,
                    q_local=cand.q_local,
                    winding=0,
                    polarity=basin.core_polarity,
                    area_m2=morph.area_m2,
                    radius_m=morph.equivalent_radius_m,
                    perimeter_m=morph.perimeter_m,
                    contour_uv_m=(
                        morph.outer_contour.points_uv_m
                        if morph.outer_contour is not None
                        else None
                    ),
                    confidence=0.8,
                    topology_quality="under_resolved" if cand.under_resolved else "ok",
                    fit_quality="edge_clipped",
                    quality=primary_quality(codes_str, default="not_identifiable"),
                    reason_codes=codes_str,
                )
            )
            continue

        # 3. Skyrmion / Antiskyrmion in out-of-plane background
        if bg.regime == "out_of_plane":
            if cand.winding == -1 and abs(cand.q_local) >= 0.35:
                t_cls: TextureClass = "antiskyrmion"
                circ_val: int | None = None
            elif cand.winding == 1 and abs(cand.q_local) >= 0.35:
                t_cls, circ_val = _classify_skyrmion_helicity(cand.helicity_rad)
            elif morph.is_clipped and abs(cand.q_local) >= 0.30:
                # Boundary-clipped skyrmion where closed loop hits edge
                t_cls = "skyrmion"
                circ_val = None
            else:
                t_cls = "unclassified"
                circ_val = cand.circulation
                rcodes.append("ambiguous")

            if cand.under_resolved or wrapped_moment_c is None:
                c_uv = None
                c_method = "none"
                if not cand.under_resolved:
                    rcodes.append("not_identifiable")
            else:
                c_uv = wrapped_moment_c
                c_method = "signed_charge_moment"

            codes_sky = merge_reason_codes(rcodes)
            sig = 0.20 * h
            raw_detections.append(
                TextureDetectionV1(
                    detection_id="pending",
                    frame_id=frame.frame_id,
                    object_id=frame.support.object_id,
                    texture_class=t_cls,
                    center_m=c_uv,
                    center_xyz_m=(
                        frame.support.uv_to_xyz(c_uv[0], c_uv[1]) if c_uv is not None else None
                    ),
                    center_method=c_method,  # type: ignore[arg-type]
                    contour_center_m=wrapped_contour_c,
                    q_local=cand.q_local,
                    winding=cand.winding,
                    polarity=basin.core_polarity,
                    circulation=circ_val,
                    helicity_rad=cand.helicity_rad,
                    area_m2=morph.area_m2,
                    radius_m=morph.equivalent_radius_m,
                    axes_m=morph.semi_axes_m,
                    orientation_rad=morph.orientation_rad,
                    perimeter_m=morph.perimeter_m,
                    circularity=morph.circularity,
                    wall_width_m=cand.wall_width_m,
                    wall_width_method=cand.wall_width_method,
                    contour_uv_m=(
                        morph.outer_contour.points_uv_m
                        if morph.outer_contour is not None
                        else None
                    ),
                    center_uncertainty_m=(sig, sig) if c_uv is not None else None,
                    center_covariance_m2=((sig * sig, 0.0), (0.0, sig * sig)) if c_uv is not None else None,
                    confidence=0.98 if not codes_sky else 0.55,
                    topology_quality="under_resolved" if cand.under_resolved else "ok",
                    fit_quality="edge_clipped" if morph.is_clipped else "ok",
                    quality=primary_quality(codes_sky, default="ok"),
                    reason_codes=codes_sky,
                )
            )
            continue

        # 4. Vortex / Antivortex in in-plane background
        # Gaussian core radius from exact half-max contour area A_hm = pi * r_c^2 * ln(2)
        core_r = (
            float(math.sqrt(morph.area_m2 / (math.pi * math.log(2.0))))
            if morph.area_m2 > 0.0
            else None
        )
        if cand.winding == 1:
            t_cls = "vortex"
            circ_v = cand.circulation if cand.circulation in (-1, 1) else (
                1 if (cand.helicity_rad or 0.0) >= 0.0 else -1
            )
        elif cand.winding == -1:
            t_cls = "antivortex"
            circ_v = None
        else:
            t_cls = "unclassified"
            circ_v = None
            rcodes.append("ambiguous")

        if cand.under_resolved:
            c_uv = None
            c_method = "none"
        elif wrapped_sub_c is not None:
            c_uv = wrapped_sub_c
            c_method = "vortex_subpixel_fit"
        elif wrapped_moment_c is not None:
            c_uv = wrapped_moment_c
            c_method = "signed_charge_moment"
        else:
            c_uv = None
            c_method = "none"
            rcodes.append("not_identifiable")

        codes_v = merge_reason_codes(rcodes)
        sig = 0.15 * h
        raw_detections.append(
            TextureDetectionV1(
                detection_id="pending",
                frame_id=frame.frame_id,
                object_id=frame.support.object_id,
                texture_class=t_cls,
                center_m=c_uv,
                center_xyz_m=(
                    frame.support.uv_to_xyz(c_uv[0], c_uv[1]) if c_uv is not None else None
                ),
                center_method=c_method,  # type: ignore[arg-type]
                contour_center_m=wrapped_contour_c,
                subpixel_center_m=wrapped_sub_c,
                q_local=cand.q_local,
                winding=cand.winding,
                polarity=basin.core_polarity,
                circulation=circ_v,
                helicity_rad=cand.helicity_rad,
                area_m2=morph.area_m2,
                radius_m=core_r,
                core_radius_m=core_r,
                axes_m=(
                    (
                        morph.semi_axes_m[0] / math.sqrt(math.log(2.0)),
                        morph.semi_axes_m[1] / math.sqrt(math.log(2.0)),
                    )
                    if morph.semi_axes_m is not None
                    else None
                ),
                orientation_rad=morph.orientation_rad,
                perimeter_m=morph.perimeter_m,
                circularity=morph.circularity,
                contour_uv_m=(
                    morph.outer_contour.points_uv_m
                    if morph.outer_contour is not None
                    else None
                ),
                center_uncertainty_m=(sig, sig) if c_uv is not None else None,
                center_covariance_m2=((sig * sig, 0.0), (0.0, sig * sig)) if c_uv is not None else None,
                confidence=0.98 if not codes_v else 0.55,
                topology_quality="under_resolved" if cand.under_resolved else "ok",
                fit_quality="edge_clipped" if morph.is_clipped else "ok",
                quality=primary_quality(codes_v, default="ok"),
                reason_codes=codes_v,
            )
        )

    # Canonical spatial sorting + deterministic detection_id assignment
    def _det_sort_key(d: TextureDetectionV1) -> tuple[str, float, float, str]:
        pt = d.center_m or d.contour_center_m or (0.0, 0.0)
        return (d.object_id, round(pt[0], 15), round(pt[1], 15), d.texture_class)

    raw_detections.sort(key=_det_sort_key)
    final_detections = tuple(
        replace(
            d,
            detection_id=deterministic_id(
                "det",
                frame.frame_id,
                d.object_id,
                rank,
                d.texture_class,
                d.center_m or d.contour_center_m,
            ),
        )
        for rank, d in enumerate(raw_detections)
    )

    scene_cls = (
        "stripe"
        if (scene_has_stripe and all(d.texture_class == "stripe" for d in final_detections))
        else ("localized_textures" if final_detections else "uniform")
    )
    frame_codes = merge_reason_codes(
        frame_base_codes,
        *(d.reason_codes for d in final_detections if "ambiguous" in d.reason_codes or "under_resolved" in d.reason_codes),
    )

    removed_q = math.fsum(q for _, q in rejected if q is not None and math.isfinite(q))
    removed_area = math.fsum(
        float(np.sum(triang.triangle_areas_m2[basin.basin_triangle_indices])) for basin, _ in rejected
    )
    q_assigned = None if partition.q_assigned is None else partition.q_assigned - removed_q
    residual = None if partition.q_total is None or q_assigned is None else partition.q_total - q_assigned
    return TextureFrameResultV1(
        frame_id=frame.frame_id,
        sequence=frame.sequence,
        time_s=frame.source_time_s,
        time_kind=frame.time_kind,
        object_id=frame.support.object_id,
        scene_class=scene_cls,  # type: ignore[arg-type]
        q_total=partition.q_total,
        q_assigned=q_assigned,
        q_unassigned_residual=residual,
        total_area_m2=partition.total_area_m2,
        assigned_area_m2=max(0.0, partition.assigned_area_m2 - removed_area),
        unassigned_area_m2=partition.unassigned_area_m2 + removed_area,
        detections=final_detections,
        triangle_charges=charge_res.triangle_charges,
        energy_J=frame.energy_J,
        quality=primary_quality(frame_codes, default="ok"),
        reason_codes=frame_codes,
    )
