"""Tests for single-frame texture topology, classification, morphology, and 2x/4x grid convergence."""

from __future__ import annotations

import math
from pathlib import Path
import sys

import numpy as np
import pytest

# Make fixtures/magnetic_textures/generate.py importable directly
sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures.magnetic_textures.generate import (
    build_reference_manifest,
    make_bimeron_plane,
    make_multi_skyrmion_plane,
    make_skyrmion_plane,
    make_skyrmionium_plane,
    make_stripe_domain_plane,
    make_uniform_plane,
    make_vortex_plane,
)

from fullmag.analysis.textures.detectors import detect_textures
from fullmag.analysis.textures.models import TextureConfigV1
from fullmag.analysis.textures.sources import open_texture_frames_from_array
from fullmag.analysis.textures.topology import compute_oriented_charge


def _frame_from_case(case, *, orientation_sign: int = 1):
    stream = open_texture_frames_from_array(
        case.magnetization,
        cell_size_m=case.cell_size_m,
        origin_m=case.origin_m,
        plane=case.plane,
        orientation_sign=orientation_sign,
    )
    return next(iter(stream))


def test_fixture_manifest_covers_all_canonical_texture_types() -> None:
    manifest = build_reference_manifest()
    assert "uniform" in manifest
    assert "stripe" in manifest
    assert "vortex_P+1_C+1" in manifest
    assert "vortex_P-1_C-1" in manifest
    assert "antivortex_P+1_C+1" in manifest
    assert "neel_skyrmion_P-1_chi+1" in manifest
    assert "bloch_skyrmion_P-1_chi+1" in manifest
    assert "antiskyrmion_P-1_chi+1" in manifest
    assert "skyrmionium" in manifest
    assert "bimeron" in manifest


def test_uniform_and_stripe_domain_without_unique_point_center() -> None:
    uniform_res = detect_textures(_frame_from_case(make_uniform_plane()))
    assert uniform_res.scene_class == "uniform"
    assert len(uniform_res.detections) == 0
    assert uniform_res.q_total == pytest.approx(0.0, abs=1e-12)
    assert uniform_res.unassigned_area_m2 == pytest.approx(uniform_res.total_area_m2)

    stripe_res = detect_textures(_frame_from_case(make_stripe_domain_plane()))
    assert stripe_res.scene_class == "stripe"
    assert abs(stripe_res.q_total or 0.0) < 0.05
    assert len(stripe_res.detections) == 1
    det = stripe_res.detections[0]
    assert det.texture_class == "stripe"
    assert det.center_m is None
    assert det.contour_center_m is not None
    assert "edge_clipped" in det.reason_codes
    assert "not_identifiable" in det.reason_codes


@pytest.mark.parametrize("polarity", [1, -1])
@pytest.mark.parametrize("circulation", [1, -1])
def test_vortex_four_polarity_circulation_combinations_and_subpixel_center(
    polarity: int,
    circulation: int,
) -> None:
    true_center = (81.35e-9, 78.65e-9)
    true_rc = 12.0e-9
    case = make_vortex_plane(
        nu=84,
        nv=84,
        du=2.0e-9,
        dv=2.0e-9,
        center_uv_m=true_center,
        polarity=polarity,
        circulation=circulation,
        winding=1,
        core_radius_m=true_rc,
    )
    res = detect_textures(_frame_from_case(case))
    assert res.scene_class == "localized_textures"
    assert len(res.detections) == 1
    det = res.detections[0]
    assert det.texture_class == "vortex"
    assert det.polarity == polarity
    assert det.circulation == circulation
    assert det.winding == 1
    assert det.q_local == pytest.approx(0.5 * polarity, abs=0.04)
    assert det.helicity_rad == pytest.approx(circulation * math.pi / 2.0, abs=0.08)
    assert det.center_m is not None
    assert math.hypot(det.center_m[0] - true_center[0], det.center_m[1] - true_center[1]) < 0.25e-9
    assert det.core_radius_m == pytest.approx(true_rc, rel=0.03)


@pytest.mark.parametrize("polarity", [1, -1])
def test_antivortex_winding_and_signed_half_charge(polarity: int) -> None:
    true_center = (80.0e-9, 80.0e-9)
    case = make_vortex_plane(
        center_uv_m=true_center,
        polarity=polarity,
        circulation=1,
        winding=-1,
        core_radius_m=12.0e-9,
    )
    res = detect_textures(_frame_from_case(case))
    assert len(res.detections) == 1
    det = res.detections[0]
    assert det.texture_class == "antivortex"
    assert det.winding == -1
    assert det.polarity == polarity
    assert det.q_local == pytest.approx(-0.5 * polarity, abs=0.04)
    assert det.center_m is not None
    assert math.hypot(det.center_m[0] - true_center[0], det.center_m[1] - true_center[1]) < 0.3e-9


@pytest.mark.parametrize(
    ("kind", "chirality", "core_polarity", "exp_class", "exp_w", "exp_q", "exp_hel"),
    [
        ("neel", 1, -1, "neel_skyrmion", 1, -1.0, 0.0),
        ("neel", -1, -1, "neel_skyrmion", 1, -1.0, math.pi),
        ("bloch", 1, -1, "bloch_skyrmion", 1, -1.0, math.pi / 2.0),
        ("bloch", -1, 1, "bloch_skyrmion", 1, 1.0, -math.pi / 2.0),
        ("antiskyrmion", 1, -1, "antiskyrmion", -1, 1.0, 0.0),
        ("antiskyrmion", 1, 1, "antiskyrmion", -1, -1.0, 0.0),
    ],
)
def test_skyrmion_neel_bloch_and_antiskyrmion_invariants(
    kind: str,
    chirality: int,
    core_polarity: int,
    exp_class: str,
    exp_w: int,
    exp_q: float,
    exp_hel: float,
) -> None:
    case = make_skyrmion_plane(
        nu=110,
        nv=110,
        du=2.0e-9,
        dv=2.0e-9,
        center_uv_m=(110.4e-9, 108.7e-9),
        radius_m=22.0e-9,
        wall_width_m=5.0e-9,
        core_polarity=core_polarity,
        kind=kind,  # type: ignore[arg-type]
        chirality=chirality,
    )
    res = detect_textures(_frame_from_case(case))
    assert len(res.detections) == 1
    det = res.detections[0]
    assert det.texture_class == exp_class
    assert det.winding == exp_w
    assert det.polarity == core_polarity
    assert det.q_local == pytest.approx(exp_q, abs=0.02)
    assert det.helicity_rad is not None
    # Compare phase modulo 2*pi
    phase_err = abs(math.atan2(math.sin(det.helicity_rad - exp_hel), math.cos(det.helicity_rad - exp_hel)))
    assert phase_err < 0.08
    assert det.center_m is not None
    assert math.hypot(det.center_m[0] - 110.4e-9, det.center_m[1] - 108.7e-9) < 0.3e-9
    assert det.contour_center_m is not None
    assert math.hypot(det.contour_center_m[0] - 110.4e-9, det.contour_center_m[1] - 108.7e-9) < 0.3e-9
    assert det.radius_m == pytest.approx(22.0e-9, rel=0.015)
    assert det.circularity == pytest.approx(1.0, abs=0.02)
    assert det.wall_width_m == pytest.approx(5.0e-9, rel=0.12)
    assert det.wall_width_method == "theta_slope_at_zero_mn"


def test_skyrmionium_detects_inner_and_outer_contours_with_zero_net_charge() -> None:
    case = make_skyrmionium_plane(
        nu=130,
        nv=130,
        du=2.0e-9,
        dv=2.0e-9,
        center_uv_m=(130.0e-9, 130.0e-9),
        inner_radius_m=18.0e-9,
        outer_radius_m=38.0e-9,
        wall_width_m=4.5e-9,
    )
    res = detect_textures(_frame_from_case(case))
    assert abs(res.q_total or 0.0) < 0.02
    assert len(res.detections) == 1
    det = res.detections[0]
    assert det.texture_class == "skyrmionium"
    assert abs(det.q_local or 1.0) < 0.05
    assert det.contour_uv_m is not None and len(det.contour_uv_m) > 20
    assert det.inner_contour_uv_m is not None and len(det.inner_contour_uv_m) > 12
    assert det.center_m is not None
    assert math.hypot(det.center_m[0] - 130.0e-9, det.center_m[1] - 130.0e-9) < 1.0e-9
    assert det.radius_m == pytest.approx(38.0e-9, rel=0.04)
    assert len(det.subcomponents) == 2
    assert det.subcomponents[0]["radius_m"] == pytest.approx(18.0e-9, rel=0.06)


def test_bimeron_pairs_opposite_polarity_merons_and_recovers_dipole_axis() -> None:
    target_angle = 0.55  # rad
    case = make_bimeron_plane(
        nu=130,
        nv=130,
        du=2.0e-9,
        dv=2.0e-9,
        center_uv_m=(130.0e-9, 130.0e-9),
        radius_m=18.0e-9,
        wall_width_m=5.0e-9,
        vorticity=1,
        axis_angle_rad=target_angle,
        background_sign=1,
    )
    res = detect_textures(_frame_from_case(case))
    assert len(res.detections) == 1
    det = res.detections[0]
    assert det.texture_class == "bimeron"
    assert det.component_count == 2
    assert len(det.subcomponents) == 2
    assert {c["polarity"] for c in det.subcomponents} == {-1, 1}
    assert abs(det.q_local or 0.0) == pytest.approx(1.0, abs=0.06)
    assert det.center_m is not None
    assert math.hypot(det.center_m[0] - 130.0e-9, det.center_m[1] - 130.0e-9) < 2.0e-9
    assert det.orientation_rad is not None
    # Axis line orientation modulo pi matches target_angle
    ang_diff = abs(math.sin(det.orientation_rad - target_angle))
    assert ang_diff < 0.08


def test_elliptical_skyrmion_semi_axes_orientation_and_clipped_contour_warning() -> None:
    a_true, b_true = 28.0e-9, 16.0e-9
    theta_true = 0.42
    case = make_skyrmion_plane(
        nu=120,
        nv=120,
        du=2.0e-9,
        dv=2.0e-9,
        center_uv_m=(120.0e-9, 120.0e-9),
        semi_axes_m=(a_true, b_true),
        ellipse_angle_rad=theta_true,
        wall_width_m=4.5e-9,
    )
    res = detect_textures(_frame_from_case(case))
    assert len(res.detections) == 1
    det = res.detections[0]
    assert det.axes_m is not None
    assert det.axes_m[0] == pytest.approx(a_true, rel=0.025)
    assert det.axes_m[1] == pytest.approx(b_true, rel=0.025)
    assert det.area_m2 == pytest.approx(math.pi * a_true * b_true, rel=0.025)
    assert det.radius_m == pytest.approx(math.sqrt(a_true * b_true), rel=0.015)
    assert det.orientation_rad == pytest.approx(theta_true, abs=0.04)
    assert det.circularity is not None and 0.65 < det.circularity < 0.96

    # Clipped skyrmion touching the x=0 edge refuses closed-ellipse axes and flags edge_clipped
    clipped_case = make_skyrmion_plane(
        nu=100,
        nv=100,
        du=2.0e-9,
        dv=2.0e-9,
        center_uv_m=(8.0e-9, 100.0e-9),
        radius_m=22.0e-9,
        wall_width_m=4.5e-9,
    )
    clipped_res = detect_textures(_frame_from_case(clipped_case))
    assert len(clipped_res.detections) == 1
    cdet = clipped_res.detections[0]
    assert "edge_clipped" in cdet.reason_codes
    assert cdet.axes_m is None


def test_grid_convergence_2x_and_4x_refinement_and_canonical_planes() -> None:
    true_center = (97.3e-9, 103.6e-9)
    true_radius = 22.0e-9
    domain_m = 200.0e-9

    center_errors = []
    radius_rel_errors = []
    for factor in (1, 2, 4):
        n_cells = 50 * factor  # h = 4 nm, 2 nm, 1 nm
        h = domain_m / n_cells
        case = make_skyrmion_plane(
            nu=n_cells,
            nv=n_cells,
            du=h,
            dv=h,
            center_uv_m=true_center,
            radius_m=true_radius,
            wall_width_m=5.5e-9,
            kind="neel",
        )
        res = detect_textures(_frame_from_case(case))
        assert len(res.detections) == 1
        det = res.detections[0]
        assert det.texture_class == "neel_skyrmion"
        assert det.center_m is not None and det.radius_m is not None
        c_err = math.hypot(det.center_m[0] - true_center[0], det.center_m[1] - true_center[1])
        r_rel = abs(det.radius_m - true_radius) / true_radius
        assert c_err < 0.5 * h
        assert r_rel < 0.02
        center_errors.append(c_err)
        radius_rel_errors.append(r_rel)

    assert center_errors[-1] <= center_errors[0]
    assert radius_rel_errors[-1] < radius_rel_errors[0]

    # Verify canonical planes xz, yz and support orientation reversal
    for plane in ("xy", "xz", "yz"):
        c_fwd = make_skyrmion_plane(plane=plane, core_polarity=-1)
        r_fwd = detect_textures(_frame_from_case(c_fwd, orientation_sign=1))
        r_rev = detect_textures(_frame_from_case(c_fwd, orientation_sign=-1))
        assert r_fwd.q_total == pytest.approx(-1.0, abs=0.02)
        assert r_rev.q_total == pytest.approx(+1.0, abs=0.02)


def test_under_resolved_antipodal_zero_and_nan_guards_and_partition_balance() -> None:
    # Multi-core partition balance check: Q_total - sum(Q_local) == q_unassigned_residual
    m_two = make_multi_skyrmion_plane(
        [(55.0e-9, 50.0e-9), (145.0e-9, 50.0e-9)],
        nu=200,
        nv=100,
        du=1.0e-9,
        dv=1.0e-9,
    )
    frame_two = next(iter(open_texture_frames_from_array(m_two, cell_size_m=(1e-9, 1e-9))))
    res_two = detect_textures(frame_two)
    assert len(res_two.detections) == 2
    assert res_two.unassigned_area_m2 > 0.0
    assert res_two.assigned_area_m2 + res_two.unassigned_area_m2 == pytest.approx(
        res_two.total_area_m2, rel=1e-12
    )
    q_sum = sum(d.q_local or 0.0 for d in res_two.detections)
    assert res_two.q_assigned == pytest.approx(q_sum, abs=1e-12)
    assert res_two.q_unassigned_residual == pytest.approx((res_two.q_total or 0.0) - q_sum, abs=1e-12)
    assert abs(res_two.q_unassigned_residual or 1.0) < 0.02

    # Under-resolved edge (>= pi/2)
    rough = np.zeros((2, 2, 3), dtype=np.float64)
    rough[..., 2] = 1.0
    rough[0, 0] = (1.0, 0.0, 0.0)
    f_rough = next(iter(open_texture_frames_from_array(rough, cell_size_m=(2e-9, 2e-9))))
    r_rough = detect_textures(f_rough)
    assert "under_resolved" in r_rough.reason_codes
    assert r_rough.q_total is not None and math.isfinite(r_rough.q_total)

    # Antipodal pair -> strictly invalid / not_identifiable (q_total is None, NOT 0)
    antipodal = np.zeros((2, 2, 3), dtype=np.float64)
    antipodal[..., 2] = 1.0
    antipodal[0, 1, 2] = -1.0
    f_anti = next(iter(open_texture_frames_from_array(antipodal, cell_size_m=(2e-9, 2e-9))))
    r_anti = detect_textures(f_anti)
    assert r_anti.scene_class == "invalid"
    assert r_anti.q_total is None
    assert "not_identifiable" in r_anti.reason_codes

    with pytest.raises(ValueError, match="Exceptional/antipodal"):
        compute_oriented_charge(
            np.array([[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
            [[0, 1, 2]],
            strict=True,
        )

    # Zero vector and NaN -> invalid / not_identifiable
    for bad_val in (0.0, np.nan):
        bad_field = np.zeros((2, 2, 3), dtype=np.float64)
        bad_field[..., 2] = 1.0
        bad_field[1, 1] = (0.0, 0.0, bad_val)
        f_bad = next(iter(open_texture_frames_from_array(bad_field, cell_size_m=(2e-9, 2e-9))))
        r_bad = detect_textures(f_bad)
        assert r_bad.scene_class == "invalid"
        assert r_bad.q_total is None
        assert "not_identifiable" in r_bad.reason_codes
