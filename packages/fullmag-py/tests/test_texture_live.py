"""Causal live tracking uses physical frames and preserves track identity."""
from __future__ import annotations

import numpy as np
import pytest

from fixtures.magnetic_textures.generate import make_skyrmion_plane, make_uniform_plane
from fullmag.analysis.textures.live import process_live_frame


def snapshot(case, *, step, time):
    magnetization = np.asarray(case.magnetization, dtype=float)
    ny, nx, _ = magnetization.shape
    return {
        "kind": "active_session_snapshot", "session_id": "test", "session_epoch": 1,
        "monitor_id": "monitor", "object_id": "film", "plane": "xy", "layer": 0,
        "grid": {"nx": nx, "ny": ny, "nz": 1},
        "cell_size_m": list(case.cell_size_m), "origin_m": list(case.origin_m),
        "periodic_axes": [False, False], "object_is_full_grid": True,
        "time_s": time, "time_kind": "physical_s", "step": step,
        "latest_magnetization": magnetization.ravel().tolist(),
        "texture_family": "skyrmion",
    }


def test_uniform_does_not_invent_live_tracks():
    output = process_live_frame(snapshot(make_uniform_plane(), step=0, time=0),
                                analysis_id="a", sequence=0)
    assert output["detections"] == []
    assert output["track_samples"] == []
    assert abs(output["q_total"]) < 1e-10


def test_live_checkpoint_links_real_moving_core():
    def frame(x, step):
        case = make_skyrmion_plane(nu=80, nv=80, center_uv_m=(x, 80e-9))
        return snapshot(case, step=step, time=step * 1e-10)

    first = process_live_frame(frame(80e-9, 0), analysis_id="a", sequence=0)
    assert len(first["track_samples"]) == 1
    second = process_live_frame(frame(82e-9, 1), first["state"], analysis_id="a", sequence=1)
    assert len(second["track_samples"]) == 1
    assert second["track_samples"][0]["track_id"] == first["track_samples"][0]["track_id"]
    assert second["track_samples"][0]["velocity_m_s"] is not None
    with pytest.raises(ValueError, match="different analysis"):
        process_live_frame(frame(84e-9, 2), second["state"], analysis_id="other", sequence=2)


def test_live_rejects_nonphysical_clock():
    frame = snapshot(make_uniform_plane(), step=0, time=0)
    frame["time_kind"] = "relaxation_iteration"
    with pytest.raises(ValueError, match="physical solver time"):
        process_live_frame(frame, analysis_id="a", sequence=0)
