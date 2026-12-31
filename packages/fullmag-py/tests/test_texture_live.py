"""Causal live tracking uses physical frames and preserves track identity."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys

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


@pytest.mark.skipif(sys.platform == "win32", reason="worker memory limit uses POSIX resource")
def test_supervised_worker_handles_multiple_requests_in_one_process(tmp_path):
    request = {
        "snapshot": snapshot(make_uniform_plane(), step=0, time=0),
        "analysis_id": "a",
        "sequence": 0,
    }
    (tmp_path / "request.json").write_text(json.dumps(request), encoding="utf-8")
    env = os.environ.copy()
    env["PYTHONPATH"] = str(Path(__file__).resolve().parents[1] / "src")
    env["OPENBLAS_NUM_THREADS"] = "1"
    result = subprocess.run(
        [sys.executable, "-B", "-m", "fullmag.analysis.textures.live",
         "--serve", str(tmp_path), str(2 * 1024**3)],
        input="process\nprocess\n", capture_output=True, text=True, timeout=30, env=env,
        check=True,
    )
    assert result.stdout.splitlines() == ["FULLMAG_TEXTURE_WORKER_OK"] * 2
    output = json.loads((tmp_path / "output.json").read_text(encoding="utf-8"))
    assert output["state"]["analysis_id"] == "a"
    assert output["state"]["last_sequence"] == 0


def test_monitor_configuration_matches_replay_and_survives_checkpoint():
    from fullmag.analysis.textures.models import TextureConfigV1

    config = {"texture_family": "skyrmion", "min_abs_mz": 0.6,
              "charge_threshold": 1.5, "max_cores": 2, "power": 3.0}
    cfg = TextureConfigV1.from_dict(config)
    assert cfg.min_core_abs_mn == 0.6
    assert cfg.min_local_charge == 1.5
    assert cfg.max_cores == 2
    assert cfg.vortex_weight_power == 3.0
    assert TextureConfigV1.from_dict(cfg.to_dict()).config_hash() == cfg.config_hash()
    case = make_skyrmion_plane(nu=80, nv=80, center_uv_m=(80e-9, 80e-9))
    frame = snapshot(case, step=0, time=0)
    frame["monitor_config"] = config
    first = process_live_frame(frame, analysis_id="configured", sequence=0)
    assert first["detections"] == []
    assert first["state"]["config"] == cfg.to_dict()
    frame["monitor_config"]["charge_threshold"] = 0.25
    with pytest.raises(ValueError, match="configuration changed"):
        process_live_frame(frame, first["state"], analysis_id="configured", sequence=1)


def test_core_limit_rejects_missing_charge_and_breaks_ties_spatially():
    from types import SimpleNamespace
    from fullmag.analysis.textures.detectors import _qualify_core_candidates
    from fullmag.analysis.textures.models import TextureConfigV1

    basins = [SimpleNamespace(peak_abs_mn=0.8, peak_uv_m=(x, 0)) for x in range(4)]
    accepted, rejected = _qualify_core_candidates(
        zip(basins, [None, -1.0, 1.0, 0.9]), TextureConfigV1(max_cores=1)
    )
    assert accepted == [(basins[1], -1.0)]
    assert len(rejected) == 3
    assert _qualify_core_candidates([(basins[0], float("nan"))], TextureConfigV1())[0] == []


def test_live_rejects_nonphysical_clock():
    frame = snapshot(make_uniform_plane(), step=0, time=0)
    frame["time_kind"] = "relaxation_iteration"
    with pytest.raises(ValueError, match="physical solver time"):
        process_live_frame(frame, analysis_id="a", sequence=0)
