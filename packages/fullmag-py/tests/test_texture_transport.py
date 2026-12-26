"""Unit tests for curvilinear waveguide transport, depinning, and Hall angle v1 (Task 13)."""

from __future__ import annotations

from dataclasses import dataclass
import math
import numpy as np
import pytest

from fullmag.analysis.textures.transport import (
    CircularArcWaveguide,
    ConstrictedWaveguide,
    MIN_EDGE_DISTANCE_M,
    MIN_WINDOW_SAMPLES_V1,
    SKYRMION_HALL_ALGORITHM_VERSION_V1,
    SKYRMION_HALL_ARTIFACT_SCHEMA_V1,
    StraightWaveguide,
    SweepTransportCase,
    WaveguideJunction,
    analyze_pulse_transport_windows,
    analyze_skyrmion_hall_angle_v1,
    compute_kinematic_angle,
    estimate_depinning_interval,
    project_trajectory_to_waveguide,
)


@dataclass(frozen=True)
class _DuckHallSample:
    accepted_sequence: int
    time_s: float
    centre_m: tuple[float, float]
    topological_charge: float
    minimum_edge_distance_m: float
    signed_current_a_per_m2: float
    centre_covariance_m2: tuple[tuple[float, float], tuple[float, float]]
    provenance: dict[str, str]


def _default_source() -> dict[str, str]:
    return {
        "magnetization_quantity_id": "m",
        "magnetization_series_id": "series_01",
        "object_id": "track",
        "geometry_id": "geom_01",
        "grid_or_mesh_id": "grid_01",
        "support_id": "layer_0",
        "topological_charge_method_version": "berg_luscher_signed.v1",
    }


def _default_provenance() -> dict[str, str]:
    return {
        "scene_revision": "rev1",
        "field_revision": "f1",
        "mesh_revision": "m1",
        "mesh_generation_id": "mg1",
        "domain_generation_id": "dg1",
        "global_node_mapping_id": "gnm1",
        "cache_key_digest": "sha256:abc",
    }


def test_straight_and_circular_arc_ds_dt_vs_tangential_velocity() -> None:
    # 1. Straight tilted waveguide
    theta = math.radians(30.0)
    t_hat = np.array([math.cos(theta), math.sin(theta)])
    n_hat = np.array([-math.sin(theta), math.cos(theta)])
    wg_straight = StraightWaveguide(
        origin_m=(0.0, 0.0),
        direction=(float(t_hat[0]), float(t_hat[1])),
        length_m=500.0e-9,
        width_m=100.0e-9,
    )
    times = np.linspace(0.0, 1.0e-9, 21)
    v_s, v_u = 40.0, 5.0
    pts = np.outer(50.0e-9 + v_s * times, t_hat) + np.outer(-10.0e-9 + v_u * times, n_hat)
    proj_st = project_trajectory_to_waveguide(pts, wg_straight, times_s=times)
    assert np.allclose(proj_st.s_m, 50.0e-9 + v_s * times, atol=1.0e-15)
    assert np.allclose(proj_st.u_m, -10.0e-9 + v_u * times, atol=1.0e-15)
    assert np.allclose(proj_st.ds_dt_m_s[1:], v_s, rtol=1.0e-6)
    assert np.allclose(proj_st.v_tangent_m_s[1:], v_s, rtol=1.0e-6)
    assert np.allclose(proj_st.x_m, pts[:, 0], atol=1.0e-18)

    # 2. Circular arc of radius Rc = 200 nm (CCW from -pi/2 to 0, center at (0, 200 nm)):
    # At angle phi = -pi/2 + omega*t:
    # Centerline gamma(s) = (Rc cos(phi), 200nm + Rc sin(phi)), tangent t = (-sin(phi), cos(phi)),
    # inward left normal n = (-cos(phi), -sin(phi)) -> kappa = +1/Rc!
    # A core shifted to outer lane u = -25 nm sits at radial distance r = Rc - u = 225 nm from center!
    # Therefore ds/dt = Rc * omega, whereas physical tangential speed v_tangent = (Rc - u) * omega = (1 - kappa * u) * ds/dt!
    rc = 200.0e-9
    wg_arc = CircularArcWaveguide(
        center_m=(0.0, rc),
        radius_m=rc,
        start_angle_rad=-0.5 * math.pi,
        arc_angle_rad=0.5 * math.pi,
        width_m=100.0e-9,
    )
    u_offset = -25.0e-9  # outer lane -> r = 225 nm
    r_actual = rc - u_offset
    omega = 0.4e9  # rad/s
    t_arc = np.linspace(0.0, 0.8e-9, 81)
    phi = -0.5 * math.pi + omega * t_arc
    pts_arc = np.column_stack([r_actual * np.cos(phi), rc + r_actual * np.sin(phi)])
    vel_arc = np.column_stack([-r_actual * omega * np.sin(phi), r_actual * omega * np.cos(phi)])

    proj_arc = project_trajectory_to_waveguide(
        pts_arc,
        wg_arc,
        times_s=t_arc,
        velocities_m_s=vel_arc,
    )
    expected_ds_dt = rc * omega
    expected_v_tan = r_actual * omega
    assert np.allclose(proj_arc.u_m, u_offset, atol=1.0e-14)
    assert np.allclose(proj_arc.metric_scale_factor, 1.0 - (1.0 / rc) * u_offset, atol=1.0e-12)
    assert np.allclose(proj_arc.ds_dt_m_s, expected_ds_dt, rtol=1.0e-6)
    assert np.allclose(proj_arc.v_tangent_m_s, expected_v_tan, rtol=1.0e-6)
    assert proj_arc.v_tangent_m_s[10] > proj_arc.ds_dt_m_s[10] * 1.10


def test_constriction_boundary_clearance_and_junction_ambiguity() -> None:
    # Constriction narrows from 120 nm to 40 nm around s = 250 nm
    wg_con = ConstrictedWaveguide(
        origin_m=(0.0, 0.0),
        direction=(1.0, 0.0),
        length_m=500.0e-9,
        nominal_width_m=120.0e-9,
        neck_width_m=40.0e-9,
        neck_s_m=250.0e-9,
        neck_length_m=100.0e-9,
    )
    pts = np.array([[50.0e-9, 5.0e-9], [250.0e-9, 5.0e-9]], dtype=np.float64)
    # Circular core contour of radius 18 nm around each point
    ang = np.linspace(0.0, 2.0 * math.pi, 64, endpoint=False)
    r_core = 18.0e-9
    contours = [
        pts[0][None, :] + r_core * np.column_stack([np.cos(ang), np.sin(ang)]),
        pts[1][None, :] + r_core * np.column_stack([np.cos(ang), np.sin(ang)]),
    ]
    proj = project_trajectory_to_waveguide(pts, wg_con, contours_m=contours)
    # At s = 50 nm (half-width 60 nm, u = +5 nm): center clearance ~= 55 nm, contour ~= 37 nm
    assert proj.center_edge_clearance_m[0] == pytest.approx(55.0e-9, abs=1.0e-9)
    assert proj.contour_edge_clearance_m[0] == pytest.approx(37.0e-9, abs=1.0e-9)
    # At neck s = 250 nm (half-width 20 nm, u = +5 nm): center clearance ~= 15 nm, contour = -3 nm (clipped!)
    assert proj.center_edge_clearance_m[1] == pytest.approx(15.0e-9, abs=1.0e-9)
    assert proj.contour_edge_clearance_m[1] == pytest.approx(-3.0e-9, abs=1.0e-9)

    # X-junction of two crossing channels: point near origin is ambiguous, point far on branch_a is unambiguous
    junc = WaveguideJunction(
        branches={
            "branch_a": StraightWaveguide((0.0, 0.0), (1.0, 0.0), 400.0e-9, 80.0e-9),
            "branch_b": StraightWaveguide((200.0e-9, -200.0e-9), (0.0, 1.0), 400.0e-9, 80.0e-9),
        },
        ambiguity_tolerance_m=12.0e-9,
    )
    pts_j = np.array([[50.0e-9, 2.0e-9], [202.0e-9, 3.0e-9]], dtype=np.float64)
    proj_j = project_trajectory_to_waveguide(pts_j, junc)
    assert not proj_j.projection_ambiguous[0]
    assert proj_j.projection_ambiguous[1]
    assert proj_j.reason_codes[1] == "ambiguous_projection"


def test_pulse_relaxation_windows_and_depinning_interval() -> None:
    times = np.linspace(0.0, 10.0e-9, 101)
    # Pulse active on [1 ns, 6 ns]; motion starts after 0.4 ns delay at 1.4 ns, then relaxes +3 nm after 6 ns
    s_m = np.zeros_like(times)
    for k, t_s in enumerate(times):
        if t_s <= 1.4e-9:
            s_m[k] = 0.0
        elif t_s <= 6.0e-9:
            s_m[k] = 20.0 * (t_s - 1.4e-9)
        else:
            s_end = 20.0 * (6.0e-9 - 1.4e-9)
            s_m[k] = s_end + 3.0e-9 * (1.0 - math.exp(-(t_s - 6.0e-9) / 0.8e-9))

    win = analyze_pulse_transport_windows(
        times_s=times,
        s_m=s_m,
        u_m=np.zeros_like(s_m),
        pulse_start_s=1.0e-9,
        pulse_end_s=6.0e-9,
        motion_threshold_m=1.0e-9,
        transit_gate_s_m=(20.0e-9, 60.0e-9),
        reference_speed_m_s=25.0,
    )
    assert win.start_delay_s == pytest.approx(0.45e-9, abs=0.12e-9)
    assert win.steady_velocity_m_s == pytest.approx(20.0, rel=0.02)
    assert win.relative_velocity == pytest.approx(0.80, rel=0.02)
    assert win.transit_time_s == pytest.approx(2.0e-9, abs=0.12e-9)
    assert win.post_off_displacement_m == pytest.approx(3.0e-9, rel=0.05)

    # Depinning sweep under constant 10 ns observation protocol:
    # Note that J = 3e10 moves slowly at 1.0 m/s -> 10 nm displacement >= 4 nm threshold -> depinned (slow motion != pinning!)
    cases = [
        SweepTransportCase(drive_value=1.0e10, observation_duration_s=10.0e-9, net_displacement_m=0.4e-9, steady_speed_m_s=0.0),
        SweepTransportCase(drive_value=2.0e10, observation_duration_s=10.0e-9, net_displacement_m=1.2e-9, steady_speed_m_s=0.02),
        SweepTransportCase(drive_value=3.0e10, observation_duration_s=10.0e-9, net_displacement_m=10.0e-9, steady_speed_m_s=1.0),
        SweepTransportCase(drive_value=4.0e10, observation_duration_s=10.0e-9, net_displacement_m=35.0e-9, steady_speed_m_s=3.5),
    ]
    depin = estimate_depinning_interval(
        cases,
        displacement_threshold_m=4.0e-9,
        min_steady_speed_m_s=0.5,
    )
    assert depin.status == "bracketed"
    assert depin.lower_pinned_drive == pytest.approx(2.0e10)
    assert depin.upper_depinned_drive == pytest.approx(3.0e10)

    # Mismatched observation duration must be rejected!
    bad_cases = cases + [
        SweepTransportCase(drive_value=5.0e10, observation_duration_s=2.0e-9, net_displacement_m=8.0e-9, steady_speed_m_s=4.0)
    ]
    with pytest.raises(ValueError, match="observation"):
        estimate_depinning_interval(bad_cases)


def test_kinematic_angle_vs_qualified_skyrmion_hall_angle_v1() -> None:
    prov = _default_provenance()
    src = _default_source()
    n = 25
    assert n >= MIN_WINDOW_SAMPLES_V1
    dt = 10.0e-12  # 240 ps total >= 100 ps
    vx, vy = 30.0, 12.0  # speed > 1 m/s, displacement ~ 7.7 nm >= 4 nm
    expected_angle = math.atan2(vy, vx)
    cov = ((0.25e-18, 0.0), (0.0, 0.25e-18))  # sigma = 0.5 nm

    samples_ok = [
        _DuckHallSample(
            accepted_sequence=k + 1,
            time_s=k * dt,
            centre_m=(vx * k * dt, vy * k * dt),
            topological_charge=-1.0,
            minimum_edge_distance_m=30.0e-9,
            signed_current_a_per_m2=5.0e11,
            centre_covariance_m2=cov,
            provenance=prov,
        )
        for k in range(n)
    ]

    hall_ok = analyze_skyrmion_hall_angle_v1(samples_ok, source=src)
    assert hall_ok.reason_code is None
    assert hall_ok.angle_rad == pytest.approx(expected_angle, abs=1.0e-12)
    assert hall_ok.v_parallel_m_per_s == pytest.approx(vx, rel=1.0e-12)
    assert hall_ok.v_perp_m_per_s == pytest.approx(vy, rel=1.0e-12)
    assert hall_ok.accepted_interval == (0, n - 1, n)
    assert hall_ok.directional_coherence == pytest.approx(1.0, abs=1.0e-12)
    assert hall_ok.angle_variance_rad2 is not None and hall_ok.angle_variance_rad2 > 0.0
    art = hall_ok.artifact_v1()
    assert art["schema_version"] == SKYRMION_HALL_ARTIFACT_SCHEMA_V1
    assert art["algorithm_version"] == SKYRMION_HALL_ALGORITHM_VERSION_V1

    # Reverse transverse axis flips sign of v_perp and angle_rad
    hall_rev = analyze_skyrmion_hall_angle_v1(
        samples_ok, source=src, reverse_transverse_axis=True
    )
    assert hall_rev.angle_rad == pytest.approx(-expected_angle, abs=1.0e-12)

    # Edge-confined motion (edge distance 10 nm < 16 nm):
    # kinematic angle still reports trajectory direction, whereas qualified Hall angle rejects!
    samples_edge = [
        _DuckHallSample(
            accepted_sequence=s.accepted_sequence,
            time_s=s.time_s,
            centre_m=s.centre_m,
            topological_charge=s.topological_charge,
            minimum_edge_distance_m=10.0e-9,
            signed_current_a_per_m2=s.signed_current_a_per_m2,
            centre_covariance_m2=s.centre_covariance_m2,
            provenance=prov,
        )
        for s in samples_ok
    ]
    assert 10.0e-9 < MIN_EDGE_DISTANCE_M
    kin = compute_kinematic_angle(samples_edge, drive_axis=(1.0, 0.0))
    assert kin.kinematic_angle_rad == pytest.approx(expected_angle, abs=1.0e-12)
    assert kin.edge_confined

    hall_edge = analyze_skyrmion_hall_angle_v1(samples_edge, source=src)
    assert hall_edge.angle_rad is None
    assert hall_edge.reason_code == "edge_contaminated"

    # Insufficient samples (< 21)
    hall_short = analyze_skyrmion_hall_angle_v1(samples_ok[:15], source=src)
    assert hall_short.angle_rad is None
    assert hall_short.reason_code == "insufficient_samples"

    # Topology lost (|Q| < 0.5)
    samples_bad_q = [
        _DuckHallSample(
            accepted_sequence=s.accepted_sequence,
            time_s=s.time_s,
            centre_m=s.centre_m,
            topological_charge=-0.2 if idx == 10 else -1.0,
            minimum_edge_distance_m=30.0e-9,
            signed_current_a_per_m2=s.signed_current_a_per_m2,
            centre_covariance_m2=cov,
            provenance=prov,
        )
        for idx, s in enumerate(samples_ok)
    ]
    hall_bad_q = analyze_skyrmion_hall_angle_v1(samples_bad_q, source=src)
    assert hall_bad_q.reason_code == "topology_lost"

    # Stationary (zero displacement) -> no_motion
    samples_static = [
        _DuckHallSample(
            accepted_sequence=k + 1,
            time_s=k * dt,
            centre_m=(0.0, 0.0),
            topological_charge=-1.0,
            minimum_edge_distance_m=30.0e-9,
            signed_current_a_per_m2=0.0,
            centre_covariance_m2=cov,
            provenance=prov,
        )
        for k in range(n)
    ]
    assert analyze_skyrmion_hall_angle_v1(samples_static, source=src).reason_code == "no_motion"

    # Accelerating motion with high speed CV (> 0.10) across every >=21-sample window -> no_stationary_window
    samples_accel = [
        _DuckHallSample(
            accepted_sequence=k + 1,
            time_s=k * dt,
            centre_m=(50.0e-9 * ((k / (n - 1)) ** 3), 0.0),
            topological_charge=-1.0,
            minimum_edge_distance_m=30.0e-9,
            signed_current_a_per_m2=5.0e11,
            centre_covariance_m2=cov,
            provenance=prov,
        )
        for k in range(n)
    ]
    assert (
        analyze_skyrmion_hall_angle_v1(samples_accel, source=src).reason_code
        == "no_stationary_window"
    )


def test_polyline_waveguide_transport_config_and_detection_contour_uv() -> None:
    from fullmag.analysis.textures.models import TextureDetectionV1
    from fullmag.analysis.textures.transport import WaveguideTransportConfig

    cfg = WaveguideTransportConfig(
        centerline_points_m=[(0.0, 0.0), (200.0e-9, 0.0), (400.0e-9, 0.0)],
        min_edge_clearance_m=16.0e-9,
        width_m=80.0e-9,
    )
    wg = cfg.to_waveguide()
    ang = np.linspace(0.0, 2.0 * math.pi, 32, endpoint=False)
    contour_uv = np.column_stack([100.0e-9 + 10.0e-9 * np.cos(ang), 5.0e-9 + 10.0e-9 * np.sin(ang)])
    det = TextureDetectionV1(
        detection_id="d_0",
        frame_id="f_0",
        object_id="wg",
        texture_class="neel_skyrmion",
        center_m=(100.0e-9, 5.0e-9),
        contour_uv_m=contour_uv,
    )
    proj = project_trajectory_to_waveguide([det], wg)
    assert proj.s_m[0] == pytest.approx(100.0e-9)
    assert proj.u_m[0] == pytest.approx(5.0e-9)
    assert proj.contour_edge_clearance_m[0] == pytest.approx(25.0e-9, abs=0.5e-9)


def test_direct_texture_result_v1_acceptance_in_transport_and_hall_v1() -> None:
    from fullmag.analysis.textures.models import (
        TextureDetectionV1,
        TextureFrameResultV1,
        TextureResultV1,
        TextureSourceV1,
        TextureSupportV1,
        TextureTrackSampleV1,
    )

    n = 25
    dt = 10.0e-12
    vx, vy = 25.0, 10.0
    cov = ((0.25e-18, 0.0), (0.0, 0.25e-18))

    sup = TextureSupportV1(
        support_id="sup_wg",
        object_id="wg_track",
        grid_shape_uv=(250, 50),  # 500 nm x 100 nm with 2 nm cells -> y in [0, 100 nm]
        cell_size_uv_m=(2.0e-9, 2.0e-9),
    )

    tracks = []
    dets = []
    f_sums = []
    ang = np.linspace(0.0, 2.0 * math.pi, 24, endpoint=False)
    for k in range(n):
        t_s = k * dt
        cx = 100.0e-9 + vx * t_s
        cy = 45.0e-9 + vy * t_s  # y in [45 nm, 47.4 nm] -> >= 45 nm from bottom & >= 52.6 nm from top (>= 16 nm!)
        fid = f"frm_{k}"
        did = f"det_{k}"
        contour = np.column_stack([cx + 12.0e-9 * np.cos(ang), cy + 12.0e-9 * np.sin(ang)])
        dets.append(
            TextureDetectionV1(
                detection_id=did,
                frame_id=fid,
                object_id="wg_track",
                texture_class="neel_skyrmion",
                center_m=(cx, cy),
                q_local=-1.0,
                contour_uv_m=contour,
                center_covariance_m2=cov,
            )
        )
        tracks.append(
            TextureTrackSampleV1(
                analysis_id="ana_tr",
                track_id="trk_0",
                segment_id="seg_0",
                frame_id=fid,
                sequence=k,
                time_s=t_s,
                object_id="wg_track",
                detection_id=did,
                texture_class="neel_skyrmion",
                wrapped_m=(cx, cy),
                unwrapped_m=(cx, cy),
                velocity_m_s=(vx, vy) if k > 0 else None,
                q_local=-1.0,
                center_covariance_m2=cov,
            )
        )
        f_sums.append(
            TextureFrameResultV1(
                frame_id=fid,
                sequence=k,
                time_s=t_s,
                time_kind="physical_s",
                object_id="wg_track",
                scene_class="localized_textures",
                q_total=-1.0,
                q_assigned=-1.0,
                q_unassigned_residual=0.0,
                total_area_m2=5.0e-14,
                assigned_area_m2=5.0e-14,
                unassigned_area_m2=0.0,
                detections=(),
            )
        )

    tex_res = TextureResultV1(
        analysis_id="ana_tr",
        source=TextureSourceV1(source_id="src_tr", dataset_id="ds_m"),
        support=sup,
        frame_summaries=tuple(f_sums),
        detections=tuple(dets),
        tracks=tuple(tracks),
    )

    guide = StraightWaveguide(origin_m=(0.0, 50.0e-9), direction=(1.0, 0.0), length_m=500.0e-9, width_m=100.0e-9)
    proj = project_trajectory_to_waveguide(tex_res, guide)
    assert len(proj.s_m) == n
    assert proj.s_m[0] == pytest.approx(100.0e-9)
    assert proj.u_m[0] == pytest.approx(-5.0e-9)
    assert np.all(np.isfinite(proj.contour_edge_clearance_m))

    kin = compute_kinematic_angle(tex_res, drive_axis=(1.0, 0.0))
    assert kin.kinematic_angle_rad == pytest.approx(math.atan2(vy, vx), abs=1.0e-12)
    assert not kin.edge_confined

    hall = analyze_skyrmion_hall_angle_v1(tex_res)
    assert hall.reason_code is None
    assert hall.angle_rad == pytest.approx(math.atan2(vy, vx), abs=1.0e-12)


