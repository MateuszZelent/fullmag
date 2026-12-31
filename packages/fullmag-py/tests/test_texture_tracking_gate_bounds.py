"""Nonperiodic bounds preserve causal association and avoid distant pairs."""
from dataclasses import replace

import pytest

from fullmag.analysis.textures.models import TextureConfigV1, TextureDetectionV1, TextureFrameResultV1, TextureSupportV1
from fullmag.analysis.textures.periodic import PeriodicDomain2D
from fullmag.analysis.textures.tracking import TextureTracker


def frame(seq, centers):
    detections = tuple(
        TextureDetectionV1(f"det-{seq}-{i}", f"frame-{seq}", "film", "skyrmion",
                           center, q_local=-1.0, winding=1, polarity=-1, radius_m=2e-9)
        for i, center in enumerate(centers)
    )
    return TextureFrameResultV1(
        frame_id=f"frame-{seq}", sequence=seq, time_s=seq * 1e-9, time_kind="physical_s",
        object_id="film", scene_class="localized_textures", q_total=-len(detections),
        q_assigned=-len(detections), q_unassigned_residual=0.0, total_area_m2=1e-12,
        assigned_area_m2=1e-13, unassigned_area_m2=9e-13, detections=detections,
    )


@pytest.mark.parametrize("periodic", [False, True])
def test_prediction_gate_preserves_distant_candidate_and_seams(monkeypatch, periodic):
    support = TextureSupportV1(support_id="film", object_id="film", grid_shape_uv=(200, 200),
                               cell_size_uv_m=(1e-9, 1e-9),
                               periodic_axes=(periodic, periodic),
                               period_vectors_uv_m=((200e-9, 0.0), (0.0, 200e-9)) if periodic else (None, None))
    cfg = TextureConfigV1.from_dict({"max_jump_m": 3e-9})
    tracker = TextureTracker(analysis_id="test", config=cfg)
    centers = [(float(i % 4) * 40e-9 + 1e-9, float(i // 4) * 40e-9 + 1e-9) for i in range(8)]
    initial = tracker.step_detections(frame(0, centers), support=support)
    # A previous velocity predicts a position beyond the raw jump gate.
    tracks = tuple(replace(t, last_velocity_m_s=(10.0, 0.0)) for t in initial.next_state.active_tracks)
    state = replace(initial.next_state, active_tracks=tracks)
    moved = [(x + 10e-9, y) for x, y in centers]
    calls = []
    original = PeriodicDomain2D.minimum_image_displacement

    def counted(self, a, b, **kwargs):
        calls.append((a, b))
        return original(self, a, b, **kwargs)

    monkeypatch.setattr(PeriodicDomain2D, "minimum_image_displacement", counted)
    result = tracker.step_detections(frame(1, moved), state, support=support)
    assert len(result.tracks) == 8
    assert {t.track_id for t in result.tracks} == {t.track_id for t in initial.tracks}
    assert all(t.velocity_m_s[0] == pytest.approx(10.0) for t in result.tracks)
    if not periodic:
        assert len(calls) < 64
