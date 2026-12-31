"""Tests for PBC seam stitching, oblique Bravais cells, half-period jumps, and the 9-kind event journal."""

from __future__ import annotations

import math
from pathlib import Path
import sys

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures.magnetic_textures.generate import make_multi_skyrmion_plane

from fullmag.analysis.textures.detectors import detect_textures
from fullmag.analysis.textures.events import apply_event_assignment_override
from fullmag.analysis.textures.models import (
    TEXTURE_EVENT_KINDS,
    TextureConfigV1,
    TextureDetectionV1,
    TextureFrameResultV1,
    TextureResultV1,
    TextureSourceV1,
    TextureSupportV1,
)
from fullmag.analysis.textures.periodic import PeriodicDomain2D
from fullmag.analysis.textures.sources import open_texture_frames_from_array
from fullmag.analysis.textures.tracking import TextureTracker


def test_pbc_seam_stitching_x_and_xy_corner_and_unwrapped_velocity() -> None:
    """Skyrmion crossing both x=L_x and corner (L_x, L_y) maintains Q=-1, unbroken shape, and exact velocity."""
    lx, ly = 100.0e-9, 80.0e-9
    vx_true, vy_true = 20.0, 15.0  # m/s
    times_s = [n * 1.0e-9 for n in range(6)]
    # Start at (70, 55) nm -> crosses x=100 nm between t=1 and 2 ns, and y=80 nm between t=1 and 2 ns!
    # At t=1.5 ns or integer steps: (70,55), (90,70), (110->10, 85->5), (130->30, 100->20), ...
    # Also include t=0 right ON the corner seam (0, 0) to prove 4-corner seam stitching before centroid!
    seam_plane = make_multi_skyrmion_plane(
        [(0.5e-9, 0.5e-9)],
        nu=100,
        nv=80,
        du=1.0e-9,
        dv=1.0e-9,
        radius_m=11.0e-9,
        wall_width_m=3.2e-9,
        periodic_axes=(True, True),
    )
    seam_frame = next(
        iter(
            open_texture_frames_from_array(
                seam_plane,
                cell_size_m=(1e-9, 1e-9),
                periodic_axes=(True, True),
            )
        )
    )
    seam_res = detect_textures(seam_frame)
    # Must stitch all 4 periodic box corners into ONE skyrmion with Q ~= -1 and NO edge_clipped!
    assert len(seam_res.detections) == 1
    sdet = seam_res.detections[0]
    assert sdet.q_local == pytest.approx(-1.0, abs=0.03)
    assert "edge_clipped" not in sdet.reason_codes
    assert sdet.radius_m == pytest.approx(11.0e-9, rel=0.03)

    # Dynamic diagonal crossing across both x and y periodic seams
    raw_positions = [(70.0e-9 + vx_true * t, 55.0e-9 + vy_true * t) for t in times_s]
    planes = [
        make_multi_skyrmion_plane(
            [(ux % lx, vy % ly)],
            nu=100,
            nv=80,
            du=1.0e-9,
            dv=1.0e-9,
            radius_m=10.0e-9,
            wall_width_m=3.0e-9,
            periodic_axes=(True, True),
        )
        for ux, vy in raw_positions
    ]
    frames = list(
        open_texture_frames_from_array(
            np.stack(planes, axis=0),
            cell_size_m=(1e-9, 1e-9),
            times_s=times_s,
            periodic_axes=(True, True),
        )
    )
    tracker = TextureTracker(analysis_id="ana_pbc_xy")
    state = None
    samples = []
    events = []
    for frm in frames:
        out = tracker.step(frm, state)
        samples.extend(out.tracks)
        events.extend(out.events)
        state = out.next_state

    assert len(events) == 0
    assert len({s.track_id for s in samples}) == 1
    assert samples[-1].image_shift == (1, 1)
    for idx, (smp, (exp_u, exp_v)) in enumerate(zip(samples, raw_positions)):
        assert smp.unwrapped_m is not None and smp.wrapped_m is not None
        assert 0.0 <= smp.wrapped_m[0] < lx
        assert 0.0 <= smp.wrapped_m[1] < ly
        assert smp.unwrapped_m[0] == pytest.approx(exp_u, abs=0.4e-9)
        assert smp.unwrapped_m[1] == pytest.approx(exp_v, abs=0.4e-9)
        if idx >= 1:
            assert smp.vx_m_s == pytest.approx(vx_true, abs=0.35)
            assert smp.vy_m_s == pytest.approx(vy_true, abs=0.35)


def test_oblique_periodic_vectors_and_half_period_jump_ambiguity() -> None:
    """Hexagonal oblique Bravais cell L1=(120, 0) nm, L2=(60, 104) nm and half-period jump refusal."""
    l1 = (120.0e-9, 0.0)
    l2 = (60.0e-9, 104.0e-9)
    sup = TextureSupportV1(
        support_id="sup_oblique",
        periodic_axes=(True, True),
        period_vectors_uv_m=(l1, l2),
        cell_size_uv_m=(1.0e-9, 1.0e-9),
        grid_shape_uv=(120, 104),
    )
    pdom = PeriodicDomain2D.from_support(sup)

    # Trajectory moving with constant velocity (25, 30) m/s across oblique boundaries
    vx, vy = 25.0, 30.0
    times = [n * 1.0e-9 for n in range(6)]
    true_unw = [(80.0e-9 + vx * t, 70.0e-9 + vy * t) for t in times]

    tracker = TextureTracker(analysis_id="ana_oblique")
    state = None
    samples = []
    for seq, (t, pt) in enumerate(zip(times, true_unw)):
        wrapped, _ = pdom.wrap_point(pt)
        det = TextureDetectionV1(
            detection_id=f"det_obl_{seq}",
            frame_id=f"frm_obl_{seq}",
            object_id="default",
            texture_class="neel_skyrmion",
            center_m=wrapped,
            q_local=-1.0,
            winding=1,
            polarity=-1,
            radius_m=10.0e-9,
        )
        fr = TextureFrameResultV1(
            frame_id=f"frm_obl_{seq}",
            sequence=seq,
            time_s=t,
            time_kind="physical_s",
            object_id="default",
            scene_class="localized_textures",
            q_total=-1.0,
            q_assigned=-1.0,
            q_unassigned_residual=0.0,
            total_area_m2=1e-14,
            assigned_area_m2=3e-15,
            unassigned_area_m2=7e-15,
            detections=(det,),
        )
        out = tracker.step_detections(fr, state, support=sup)
        samples.extend(out.tracks)
        state = out.next_state

    assert len({s.track_id for s in samples}) == 1
    assert samples[-1].image_shift != (0, 0)
    for idx, (s, exp_pt) in enumerate(zip(samples, true_unw)):
        assert s.unwrapped_m == pytest.approx(exp_pt, abs=1e-15)
        if idx >= 1:
            assert s.vx_m_s == pytest.approx(vx, rel=1e-12)
            assert s.vy_m_s == pytest.approx(vy, rel=1e-12)

    # Half-period jump along L1 (displacement == 60.0 nm == L1 / 2) MUST be flagged ambiguous and break track!
    half_jump_pt, _ = pdom.wrap_point((true_unw[-1][0] + 60.0e-9, true_unw[-1][1]))
    disp_check = pdom.minimum_image_displacement(samples[-1].wrapped_m, half_jump_pt)
    assert disp_check.is_half_period_ambiguous is True

    fr_half = TextureFrameResultV1(
        frame_id="frm_obl_half",
        sequence=6,
        time_s=6.0e-9,
        time_kind="physical_s",
        object_id="default",
        scene_class="localized_textures",
        q_total=-1.0,
        q_assigned=-1.0,
        q_unassigned_residual=0.0,
        total_area_m2=1e-14,
        assigned_area_m2=3e-15,
        unassigned_area_m2=7e-15,
        detections=(
            TextureDetectionV1(
                detection_id="det_obl_6",
                frame_id="frm_obl_half",
                object_id="default",
                texture_class="neel_skyrmion",
                center_m=half_jump_pt,
                q_local=-1.0,
                winding=1,
                polarity=-1,
                radius_m=10.0e-9,
            ),
        ),
    )
    out_half = tracker.step_detections(fr_half, state, support=sup)
    assert out_half.tracks[0].track_id != samples[0].track_id
    assert out_half.tracks[0].velocity_m_s is None
    assert any(e.kind == "lost" and "ambiguous" in e.reason_codes for e in out_half.events)


def test_two_identical_cores_under_pbc_seam_crossing() -> None:
    sup = TextureSupportV1(
        support_id="sup_2core_pbc",
        periodic_axes=(True, False),
        period_vectors_uv_m=((100.0e-9, 0.0), None),
        cell_size_uv_m=(1.0e-9, 1.0e-9),
        grid_shape_uv=(100, 60),
    )
    tracker = TextureTracker(analysis_id="ana_2core_pbc")
    state = None
    # Core A crosses seam 95 -> 5 -> 15 nm (+10 m/s); Core B stays interior 45 -> 55 -> 65 nm (+10 m/s)
    coords_per_frame = [
        [(95e-9, 30e-9), (45e-9, 30e-9)],
        [(5e-9, 30e-9), (55e-9, 30e-9)],
        [(15e-9, 30e-9), (65e-9, 30e-9)],
    ]
    samples = []
    for seq, pts in enumerate(coords_per_frame):
        dets = tuple(
            TextureDetectionV1(
                detection_id=f"d_{seq}_{k}",
                frame_id=f"f_{seq}",
                object_id="default",
                texture_class="neel_skyrmion",
                center_m=pt,
                q_local=-1.0,
                winding=1,
                polarity=-1,
                radius_m=8.0e-9,
            )
            for k, pt in enumerate(pts)
        )
        fr = TextureFrameResultV1(
            frame_id=f"f_{seq}",
            sequence=seq,
            time_s=seq * 1.0e-9,
            time_kind="physical_s",
            object_id="default",
            scene_class="localized_textures",
            q_total=-2.0,
            q_assigned=-2.0,
            q_unassigned_residual=0.0,
            total_area_m2=6e-15,
            assigned_area_m2=2e-15,
            unassigned_area_m2=4e-15,
            detections=dets,
        )
        out = tracker.step_detections(fr, state, support=sup)
        samples.extend(out.tracks)
        state = out.next_state

    tids = sorted({s.track_id for s in samples})
    assert len(tids) == 2
    for tid in tids:
        ts = [s for s in samples if s.track_id == tid]
        assert len(ts) == 3
        assert ts[1].vx_m_s == pytest.approx(10.0, abs=1e-9)
        assert ts[2].vx_m_s == pytest.approx(10.0, abs=1e-9)


def test_all_nine_event_kinds_and_nondestructive_override_history() -> None:
    """Exercise all 9 required event kinds: birth, exit_roi, edge_escape, annihilation_candidate,
    polarity_switch, pair_creation, pair_annihilation, merged_detection, and lost.
    """
    expected_kinds = {
        "birth",
        "exit_roi",
        "edge_escape",
        "annihilation_candidate",
        "polarity_switch",
        "pair_creation",
        "pair_annihilation",
        "merged_detection",
        "lost",
    }
    assert expected_kinds == set(TEXTURE_EVENT_KINDS)

    # Material is 200 x 200 nm; inner ROI is [20, 180] x [20, 180] nm on ROI test
    sup_full = TextureSupportV1(
        support_id="sup_events_full",
        grid_shape_uv=(200, 200),
        cell_size_uv_m=(1.0e-9, 1.0e-9),
        periodic_axes=(False, False),
    )

    def _d(
        fid: str,
        idx: int,
        x: float,
        y: float,
        *,
        cls: str = "vortex",
        q: float = 0.5,
        w: int = 1,
        pol: int = 1,
        r: float = 8.0e-9,
        area: float = 2.0e-16,
        codes: tuple[str, ...] = (),
    ) -> TextureDetectionV1:
        return TextureDetectionV1(
            detection_id=f"det_{fid}_{idx}",
            frame_id=fid,
            object_id="default",
            texture_class=cls,  # type: ignore[arg-type]
            center_m=(x, y),
            q_local=q,
            winding=w,
            polarity=pol,
            radius_m=r,
            area_m2=area,
            reason_codes=codes,  # type: ignore[arg-type]
        )

    def _fr(
        seq: int,
        dets: tuple[TextureDetectionV1, ...],
        *,
        q_tot: float | None = None,
        codes: tuple[str, ...] = (),
    ) -> TextureFrameResultV1:
        q_val = sum(d.q_local or 0.0 for d in dets) if q_tot is None else q_tot
        return TextureFrameResultV1(
            frame_id=f"frm_{seq}",
            sequence=seq,
            time_s=seq * 0.1e-9,
            time_kind="physical_s",
            object_id="default",
            scene_class="invalid" if "missing_frame" in codes else ("localized_textures" if dets else "uniform"),
            q_total=None if "missing_frame" in codes else q_val,
            q_assigned=None if "missing_frame" in codes else q_val,
            q_unassigned_residual=0.0,
            total_area_m2=4e-14,
            assigned_area_m2=1e-15,
            unassigned_area_m2=3.9e-14,
            detections=dets,
            quality="missing_frame" if "missing_frame" in codes else "ok",
            reason_codes=codes,  # type: ignore[arg-type]
        )

    observed_events = []
    all_tracks = []
    all_dets = []
    all_summaries = []

    tracker = TextureTracker(
        config=TextureConfigV1(max_gap_frames=1, max_jump_m=24.0e-9, allow_polarity_switch=True),
        analysis_id="ana_all_events",
    )
    st = None

    # Well-separated physical sites inside 200x200 nm so distinct local processes do not cross-link:
    # - C1 at (100, 100) P=+1 -> flips polarity to P=-1 at seq 2, corroborated by adjacent V-AV pair at (120, 100)&(126, 100)!
    # - C_edge at (8, 180) -> edge_escape at seq 1!
    # - C_ann at (170, 170) Q=-1 -> bulk annihilation_candidate at seq 1!
    # - C_birth_a & C_birth_b at (40, 40) & (52, 40) -> birth at seq 1, then merged_detection at (46, 40) at seq 2!
    frames_seq = [
        _fr(
            0,
            (
                _d("frm_0", 0, 100e-9, 100e-9, pol=1, q=0.5, w=1),
                _d("frm_0", 1, 8e-9, 180e-9, pol=1, q=0.5, w=1, codes=("edge_clipped",)),
                _d("frm_0", 2, 170e-9, 170e-9, pol=-1, q=-1.0, w=1, cls="neel_skyrmion"),
            ),
        ),
        _fr(
            1,
            (
                _d("frm_1", 0, 100e-9, 100e-9, pol=1, q=0.5, w=1),
                _d("frm_1", 1, 122e-9, 100e-9, pol=1, q=0.5, w=1),
                _d("frm_1", 2, 128e-9, 100e-9, pol=1, q=-0.5, w=-1, cls="antivortex"),
                _d("frm_1", 3, 40e-9, 40e-9, pol=1, q=0.5, w=1),
                _d("frm_1", 4, 52e-9, 40e-9, pol=1, q=0.5, w=1),
            ),
        ),
        _fr(
            2,
            (
                _d("frm_2", 0, 100e-9, 100e-9, pol=-1, q=-0.5, w=1),
                _d(
                    "frm_2",
                    1,
                    46e-9,
                    40e-9,
                    pol=1,
                    q=1.0,
                    w=1,
                    area=4.2e-16,
                    codes=("ambiguous",),
                ),
            ),
        ),
        # Seq 3 & 4: two consecutive missing frames exceed max_gap_frames=1 -> lost!
        _fr(3, (), codes=("missing_frame",)),
        _fr(4, (), codes=("missing_frame",)),
    ]

    for fr in frames_seq:
        out = tracker.step_detections(fr, st, support=sup_full)
        observed_events.extend(out.events)
        all_tracks.extend(out.tracks)
        all_dets.extend(out.detections)
        all_summaries.append(out.frame_result)
        st = out.next_state

    # Separate exit_roi check: ROI [30, 170] x [30, 170] inside 200x200 material; core moves 162 -> 175 nm (outside ROI, inside material)
    sup_roi = TextureSupportV1(
        support_id="sup_events_roi",
        grid_shape_uv=(200, 200),
        cell_size_uv_m=(1.0e-9, 1.0e-9),
        roi_bounds_uv_m=(30e-9, 170e-9, 30e-9, 170e-9),
    )
    tr_roi = TextureTracker(analysis_id="ana_roi")
    out_r0 = tr_roi.step_detections(_fr(0, (_d("r0", 0, 165e-9, 100e-9),)), None, support=sup_roi)
    out_r1 = tr_roi.step_detections(_fr(1, (_d("r1", 0, 176e-9, 100e-9),)), out_r0.next_state, support=sup_roi)
    observed_events.extend(out_r1.events)

    seen_kinds = {e.kind for e in observed_events}
    assert seen_kinds == expected_kinds

    pol_ev = next(e for e in observed_events if e.kind == "polarity_switch")
    assert pol_ev.status == "confirmed"
    assert len(pol_ev.evidence_refs) >= 3  # includes V-AV pair event reference!

    # Test non-destructive assignment override journal
    base_res = TextureResultV1(
        analysis_id="ana_all_events",
        source=TextureSourceV1(source_id="src_ev"),
        support=sup_full,
        frame_summaries=tuple(all_summaries),
        detections=tuple(all_dets),
        tracks=tuple(all_tracks),
        events=tuple(observed_events),
    )
    t0 = base_res.track_ids()[0]
    t1 = base_res.track_ids()[1]
    overridden = apply_event_assignment_override(
        base_res,
        from_track_id=t1,
        to_track_id=t0,
        from_sequence=0,
        reason="Manual verification merge test",
    )
    assert overridden.detections == base_res.detections
    assert len(overridden.provenance["override_history"]) == 1
    assert overridden.analysis_id != base_res.analysis_id
    assert all(s.analysis_id == overridden.analysis_id for s in overridden.tracks)
    assert len({(s.track_id, s.sequence) for s in overridden.tracks}) == len(overridden.tracks)
    assert overridden.provenance["override_history"][0]["mode"] in ("swap_suffixes", "join_fragments")
