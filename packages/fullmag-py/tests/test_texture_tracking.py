"""Tests for multi-object segmentation, 2-core opposing-motion regression, ambiguity refusal, gaps, and SciPy check."""

from __future__ import annotations

from dataclasses import replace
from pathlib import Path
import sys

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures.magnetic_textures.generate import make_multi_skyrmion_plane

from fullmag.analysis.skyrmion import SkyrmionFrame, track_skyrmion
from fullmag.analysis.textures.detectors import detect_textures
from fullmag.analysis.textures.models import (
    TextureConfigV1,
    TextureDetectionV1,
    TextureFrameResultV1,
    TextureFrameV1,
)
from fullmag.analysis.textures.sources import open_texture_frames_from_array
from fullmag.analysis.textures.tracking import TextureTracker


def test_tracker_reuses_only_equivalent_fdm_geometry(monkeypatch: pytest.MonkeyPatch) -> None:
    from fullmag.analysis.textures import detectors

    frames = list(open_texture_frames_from_array(
        np.stack([make_multi_skyrmion_plane(
            [(x * 1e-9, 20e-9)], nu=48, nv=40, du=1e-9, dv=1e-9,
            radius_m=7e-9, wall_width_m=2e-9,
        ) for x in (20, 23)]), cell_size_m=(1e-9, 1e-9), times_s=[0.0, 1e-10],
    ))
    mask = np.ones((40, 48), dtype=bool)
    support = replace(frames[0].support, active_mask=mask)
    frames = [replace(f, support=support, space_fingerprint="unchanged") for f in frames]
    original = detectors.build_fdm_support_triangulation
    builds = []

    def counted(sup):
        builds.append(sup.space_fingerprint())
        return original(sup)

    tracker = TextureTracker()

    def compare(frame, owner=tracker):
        expected = detect_textures(frame)
        with monkeypatch.context() as patch:
            patch.setattr(detectors, "build_fdm_support_triangulation", counted)
            actual = owner.step(frame).frame_result
        assert actual.to_summary_dict() == expected.to_summary_dict()
        assert [d.to_dict() for d in actual.detections] == [d.to_dict() for d in expected.detections]
        return actual

    a, b = map(compare, frames)
    assert a.detections and b.detections
    assert a.detections[0].to_dict() != b.detections[0].to_dict()
    assert len(builds) == 1
    compare(frames[1], TextureTracker())
    assert len(builds) == 2

    # Even a stale producer fingerprint cannot hide an in-place mask change.
    mask[:, :4] = False
    reduced = compare(frames[1])
    assert reduced.total_area_m2 < b.total_area_m2
    assert len(builds) == 3
    for changes in (dict(origin_m=(2e-9, 0.0, 0.0)),
                    dict(periodic_axes=(True, False), period_vectors_uv_m=((48e-9, 0.0), None)),
                    dict(u_axis=(-1.0, 0.0, 0.0), v_axis=(0.0, -1.0, 0.0))):
        support = replace(support, **changes)
        compare(replace(frames[1], support=support))
    assert len(builds) == 6


def test_two_core_opposing_motion_regression_and_permutation_invariance() -> None:
    """Task 04 flagship regression: two skyrmions moving in opposite directions at +10 and -10 m/s."""
    times_s = [0.0, 1.0e-9, 2.0e-9]
    x1_series = [50.0e-9, 60.0e-9, 70.0e-9]
    x2_series = [150.0e-9, 140.0e-9, 130.0e-9]
    y0 = 50.0e-9

    planes = [
        make_multi_skyrmion_plane(
            [(x1, y0), (x2, y0)],
            nu=200,
            nv=100,
            du=1.0e-9,
            dv=1.0e-9,
            radius_m=10.0e-9,
            wall_width_m=3.0e-9,
        )
        for x1, x2 in zip(x1_series, x2_series)
    ]

    # 1. Confirm legacy single-core track_skyrmion collapses to stationary midpoint 100 nm with Q ~= -2
    legacy = track_skyrmion(
        [SkyrmionFrame(t, p) for t, p in zip(times_s, planes)],
        cell_size_m=(1.0e-9, 1.0e-9),
        source="two_cores_legacy",
    )
    for row in legacy["samples"]:
        assert row["q"] == pytest.approx(-2.0, abs=0.05)
        assert row["x_m"] == pytest.approx(100.0e-9, abs=0.5e-9)
    assert legacy["samples"][1]["vx_m_s"] == pytest.approx(0.0, abs=0.05)

    # 2. New multi-object TextureTracker separates both trajectories and recovers +10 m/s and -10 m/s
    stream = open_texture_frames_from_array(
        np.stack(planes, axis=0),
        cell_size_m=(1.0e-9, 1.0e-9),
        times_s=times_s,
    )
    frames = list(stream)
    tracker = TextureTracker(analysis_id="ana_opposing_2core")

    state = None
    all_samples = []
    frame_results = []
    for frm in frames:
        step_out = tracker.step(frm, state)
        frame_results.append(step_out.frame_result)
        all_samples.extend(step_out.tracks)
        state = step_out.next_state

    track_ids = sorted({s.track_id for s in all_samples})
    assert len(track_ids) == 2

    by_track = {
        tid: [s for s in all_samples if s.track_id == tid]
        for tid in track_ids
    }
    # Sort the two tracks by initial x coordinate
    ordered_tracks = sorted(by_track.values(), key=lambda seq_s: seq_s[0].x_m or 0.0)
    trk_left, trk_right = ordered_tracks

    assert [s.sequence for s in trk_left] == [0, 1, 2]
    assert [s.sequence for s in trk_right] == [0, 1, 2]

    for s, exp_x in zip(trk_left, x1_series):
        assert s.x_m == pytest.approx(exp_x, abs=0.35e-9)
        assert s.y_m == pytest.approx(y0, abs=0.35e-9)
        assert s.q_local == pytest.approx(-1.0, abs=0.03)
    assert trk_left[0].velocity_m_s is None
    assert trk_left[1].vx_m_s == pytest.approx(10.0, abs=0.25)
    assert trk_left[2].vx_m_s == pytest.approx(10.0, abs=0.25)
    assert abs(trk_left[1].vy_m_s or 0.0) < 0.2

    for s, exp_x in zip(trk_right, x2_series):
        assert s.x_m == pytest.approx(exp_x, abs=0.35e-9)
        assert s.y_m == pytest.approx(y0, abs=0.35e-9)
        assert s.q_local == pytest.approx(-1.0, abs=0.03)
    assert trk_right[0].velocity_m_s is None
    assert trk_right[1].vx_m_s == pytest.approx(-10.0, abs=0.25)
    assert trk_right[2].vx_m_s == pytest.approx(-10.0, abs=0.25)
    assert abs(trk_right[1].vy_m_s or 0.0) < 0.2

    for s in trk_left[1:] + trk_right[1:]:
        assert s.ambiguity_margin is not None and s.ambiguity_margin > 0.05

    # 3. Exact invariance under arbitrary permutation of input detections on every frame!
    perm_state = None
    perm_samples = []
    for idx, fr in enumerate(frame_results):
        # Reverse detection tuple on frames 0 and 2
        permuted_dets = tuple(reversed(fr.detections)) if idx in (0, 2) else fr.detections
        permuted_fr = replace(fr, detections=permuted_dets)
        out_p = tracker.step_detections(permuted_fr, perm_state, support=frames[idx].support)
        perm_samples.extend(out_p.tracks)
        perm_state = out_p.next_state

    assert [s.to_dict() for s in perm_samples] == [s.to_dict() for s in all_samples]


def test_touching_cores_watershed_splitting_without_area_duplication() -> None:
    # Two vortex cores whose positive m_z bells overlap into one connected m_z >= 0.20 island,
    # split cleanly by marker-seeded watershed along the saddle ridge without duplicating area!
    nu, nv = 160, 100
    du = dv = 1.0e-9
    u = (np.arange(nu) + 0.5) * du
    v = (np.arange(nv) + 0.5) * dv
    uu, vv = np.meshgrid(u, v)
    rc = 11.0e-9
    # Separation 18 nm < 2 * rc so m_z at midpoint is 2 * exp(-(9/11)^2) ~= 1.025 -> normalized overlapping island!
    c1, c2 = (71.0e-9, 50.0e-9), (89.0e-9, 50.0e-9)
    r1 = np.hypot(uu - c1[0], vv - c1[1])
    r2 = np.hypot(uu - c2[0], vv - c2[1])
    phi1 = np.arctan2(vv - c1[1], uu - c1[0])
    phi2 = np.arctan2(vv - c2[1], uu - c2[0])
    g1 = np.exp(-((r1 / rc) ** 2))
    g2 = np.exp(-((r2 / rc) ** 2))
    mn_raw = 0.92 * (g1 + g2)  # peaks ~= 0.98, saddle at midpoint ~= 0.94 * 0.51 * 2? Let's make saddle ~0.48 < peaks 0.95!
    g1_s = np.exp(-((r1 / 8.5e-9) ** 2))
    g2_s = np.exp(-((r2 / 8.5e-9) ** 2))
    # Opposite circulations C1=+1 and C2=-1 co-align smoothly along +y at the midpoint saddle (80, 50)
    # while forming a single touching m_z >= 0.20 island with two peaks (0.96) and a 0.52 saddle!
    mn = np.clip(0.95 * (g1_s + g2_s), -0.99, 0.99)
    t_scale = np.sqrt(np.maximum(0.0, 1.0 - mn * mn))
    raw_ip_u = -np.sin(phi1) / (r1 + 4e-9) + np.sin(phi2) / (r2 + 4e-9)
    raw_ip_v = np.cos(phi1) / (r1 + 4e-9) - np.cos(phi2) / (r2 + 4e-9)
    ip_norm = np.maximum(np.hypot(raw_ip_u, raw_ip_v), 1.0e-12)
    m_touch = np.stack((t_scale * raw_ip_u / ip_norm, t_scale * raw_ip_v / ip_norm, mn), axis=-1)
    _ = mn_raw

    frame = next(iter(open_texture_frames_from_array(m_touch, cell_size_m=(1e-9, 1e-9))))
    res = detect_textures(frame)
    assert len(res.detections) == 2
    xs = sorted(d.x_m for d in res.detections if d.x_m is not None)
    assert len(xs) == 2
    assert xs[0] < 76.0e-9 and xs[1] > 84.0e-9
    # Disjoint partition guarantee: assigned + unassigned == total, and q_total - sum(q_local) == residual
    assert res.assigned_area_m2 + res.unassigned_area_m2 == pytest.approx(res.total_area_m2, rel=1e-12)
    assert res.unassigned_area_m2 > 0.0
    q_sum = sum(d.q_local or 0.0 for d in res.detections)
    assert res.q_unassigned_residual == pytest.approx((res.q_total or 0.0) - q_sum, abs=1e-12)


def test_ambiguity_tie_refuses_forced_id_assignment() -> None:
    # Symmetric diamond tie: at t=0 cores are at (50, 50) and (70, 50) nm;
    # at t=1 ns detections are at (60, 40) and (60, 60) nm -> both hypotheses have identical distance sqrt(200) nm!
    stream = open_texture_frames_from_array(
        np.zeros((2, 4, 4, 3), dtype=np.float64),
        cell_size_m=(30e-9, 30e-9),
        times_s=[0.0, 1.0e-9],
    )
    f0, f1 = list(stream)

    def _det(fid: str, idx: int, x: float, y: float) -> TextureDetectionV1:
        return TextureDetectionV1(
            detection_id=f"det_{fid}_{idx}",
            frame_id=fid,
            object_id="default",
            texture_class="neel_skyrmion",
            center_m=(x, y),
            q_local=-1.0,
            winding=1,
            polarity=-1,
            radius_m=10.0e-9,
        )

    fr0 = TextureFrameResultV1(
        frame_id=f0.frame_id,
        sequence=0,
        time_s=0.0,
        time_kind="physical_s",
        object_id="default",
        scene_class="localized_textures",
        q_total=-2.0,
        q_assigned=-2.0,
        q_unassigned_residual=0.0,
        total_area_m2=1.0e-14,
        assigned_area_m2=5.0e-15,
        unassigned_area_m2=5.0e-15,
        detections=(_det(f0.frame_id, 0, 50e-9, 50e-9), _det(f0.frame_id, 1, 70e-9, 50e-9)),
    )
    fr1 = TextureFrameResultV1(
        frame_id=f1.frame_id,
        sequence=1,
        time_s=1.0e-9,
        time_kind="physical_s",
        object_id="default",
        scene_class="localized_textures",
        q_total=-2.0,
        q_assigned=-2.0,
        q_unassigned_residual=0.0,
        total_area_m2=1.0e-14,
        assigned_area_m2=5.0e-15,
        unassigned_area_m2=5.0e-15,
        detections=(_det(f1.frame_id, 0, 60e-9, 40e-9), _det(f1.frame_id, 1, 60e-9, 60e-9)),
    )

    tracker = TextureTracker(analysis_id="ana_tie")
    out0 = tracker.step_detections(fr0, None, support=f0.support)
    init_ids = {s.track_id for s in out0.tracks}
    assert len(init_ids) == 2

    out1 = tracker.step_detections(fr1, out0.next_state, support=f1.support)
    new_ids = {s.track_id for s in out1.tracks}
    # Refused forced ID continuation across exact tie!
    assert init_ids.isdisjoint(new_ids)
    assert all("ambiguous" in s.reason_codes for s in out1.tracks)
    assert all(s.velocity_m_s is None for s in out1.tracks)
    assert len([e for e in out1.events if e.kind == "lost" and "ambiguous" in e.reason_codes]) == 2


def test_irregular_time_stopping_missing_frame_gap_nulls_first_velocity_after_gap() -> None:
    # Frame 0 (t=0): x=40 nm
    # Frame 1 (t=0.5 ns): x=45 nm -> vx = +10 m/s
    # Frame 2 (t=1.0 ns): missing_frame!
    # Frame 3 (t=2.0 ns): x=55 nm -> FIRST frame after gap MUST have velocity_m_s = None and new segment_id!
    # Frame 4 (t=3.5 ns): x=55 nm (stopped) -> vx = 0.0 m/s!
    times = [0.0, 0.5e-9, 1.0e-9, 2.0e-9, 3.5e-9]
    xs = [40.0e-9, 45.0e-9, 50.0e-9, 55.0e-9, 55.0e-9]
    planes = [
        make_multi_skyrmion_plane([(x, 50.0e-9)], nu=120, nv=100, du=1e-9, dv=1e-9, radius_m=10e-9)
        for x in xs
    ]
    frames = list(
        open_texture_frames_from_array(
            np.stack(planes, axis=0),
            cell_size_m=(1e-9, 1e-9),
            times_s=times,
        )
    )
    # Mark frame 2 as missing_frame
    frames[2] = TextureFrameV1.build(
        sequence=2,
        magnetization=None,
        support=frames[2].support,
        source_id=frames[2].source_id,
        source_time_s=times[2],
        time_kind="physical_s",
        quality="missing_frame",
        reason_codes=("missing_frame",),
    )

    tracker = TextureTracker(
        config=TextureConfigV1(max_gap_frames=2),
        analysis_id="ana_gap",
    )
    state = None
    samples = []
    for frm in frames:
        out = tracker.step(frm, state)
        samples.extend(out.tracks)
        state = out.next_state

    assert [s.sequence for s in samples] == [0, 1, 3, 4]
    # Same track re-acquired within max_gap_frames=2, but on a NEW segment_id after the gap!
    assert len({s.track_id for s in samples}) == 1
    assert samples[0].segment_id == samples[1].segment_id
    assert samples[2].segment_id != samples[1].segment_id
    assert samples[2].segment_id == samples[3].segment_id

    assert samples[0].velocity_m_s is None
    assert samples[1].vx_m_s == pytest.approx(10.0, abs=0.3)
    # Crucial contract: first velocity after gap MUST be None!
    assert samples[2].velocity_m_s is None
    assert samples[3].vx_m_s == pytest.approx(0.0, abs=0.05)
    assert samples[3].vy_m_s == pytest.approx(0.0, abs=0.05)


def test_clean_missing_scipy_error_when_scipy_unavailable(monkeypatch: pytest.MonkeyPatch) -> None:
    plane = make_multi_skyrmion_plane([(50e-9, 50e-9)], nu=80, nv=80, du=1e-9, dv=1e-9)
    frame = next(
        iter(
            open_texture_frames_from_array(
                plane[None, ...],
                cell_size_m=(1e-9, 1e-9),
                times_s=[0.0],
            )
        )
    )
    monkeypatch.setitem(sys.modules, "scipy", None)
    monkeypatch.setitem(sys.modules, "scipy.optimize", None)
    tracker = TextureTracker()
    with pytest.raises(ModuleNotFoundError, match=r"SciPy.*fullmag\[textures\]"):
        tracker.step(frame)
