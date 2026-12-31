"""A persistent live worker must match fresh full-detector analysis."""
import numpy as np

from fixtures.magnetic_textures.generate import make_skyrmion_plane
from fullmag.analysis.textures import detectors
from fullmag.analysis.textures.live import _LiveTrackerCache, process_live_frame
from fullmag.analysis.textures.models import TextureConfigV1


def test_periodic_live_cache_matches_fresh_tracker_and_rebuilds_on_geometry_change(monkeypatch):
    case = make_skyrmion_plane(
        nu=24, nv=24, center_uv_m=(24e-9, 24e-9),
        radius_m=8e-9, wall_width_m=3e-9, kind="bloch",
    )
    builds = []
    original = detectors.build_fdm_support_triangulation

    def counted(support):
        builds.append(support.space_fingerprint())
        return original(support)

    monkeypatch.setattr(detectors, "build_fdm_support_triangulation", counted)
    cache = _LiveTrackerCache()
    cached_state = fresh_state = None
    for i, shift in enumerate((0, 3, 7, 11)):
        field = np.roll(case.magnetization, shift, axis=1)
        snapshot = {
            "kind": "active_session_snapshot", "session_id": "test", "session_epoch": 1,
            "monitor_id": "monitor", "object_id": "film", "plane": "xy", "layer": 0,
            "grid": {"nx": 24, "ny": 24, "nz": 1},
            "cell_size_m": list(case.cell_size_m), "origin_m": list(case.origin_m),
            "periodic_axes": [True, True], "object_is_full_grid": True,
            "time_kind": "physical_s", "time_s": i * 4e-13, "step": i * 4,
            "latest_magnetization": field.ravel(), "texture_family": "skyrmion",
            "storage_policy": "tracks",
        }
        fresh = process_live_frame(snapshot, fresh_state, analysis_id="a", sequence=i)
        cached = process_live_frame(snapshot, cached_state, analysis_id="a", sequence=i,
                                    _tracker_cache=cache)
        assert cached == fresh
        assert len(cached["track_samples"]) == 1
        fresh_state, cached_state = fresh["state"], cached["state"]
    # Four uncached builds, and one qualified mesh retained by the worker.
    assert len(builds) == 5
    shifted = {**snapshot, "origin_m": [1e-9, 0.0, 0.0],
               "time_s": 4 * 4e-13, "step": 16}
    fresh = process_live_frame(shifted, fresh_state, analysis_id="a", sequence=4)
    cached = process_live_frame(shifted, cached_state, analysis_id="a", sequence=4,
                                _tracker_cache=cache)
    assert cached == fresh
    assert len(builds) == 7
    assert builds[-1] != builds[0]


def test_worker_cache_evicts_on_analysis_or_configuration_change():
    cache = _LiveTrackerCache()
    config = TextureConfigV1()
    first = cache.get("a", config)
    assert cache.get("a", TextureConfigV1.from_dict(config.to_dict())) is first
    second = cache.get("b", config)
    assert second is not first
    changed = TextureConfigV1.from_dict({"max_cores": 2})
    assert cache.get("b", changed) is not second
    assert cache.get("a", config) is not first


def test_supervised_worker_preserves_full_results_across_requests(tmp_path):
    import json
    import os
    from pathlib import Path
    import select
    import subprocess
    import sys

    import pytest
    from fullmag.analysis.textures import live

    if sys.platform == "win32":
        pytest.skip("The supervised worker uses POSIX resource limits")
    case = make_skyrmion_plane(
        nu=24, nv=24, center_uv_m=(24e-9, 24e-9),
        radius_m=8e-9, wall_width_m=3e-9, kind="bloch",
    )
    env = os.environ.copy()
    env["PYTHONPATH"] = str(Path(live.__file__).resolve().parents[3])
    env["OPENBLAS_NUM_THREADS"] = "1"
    env["OMP_NUM_THREADS"] = "1"
    process = subprocess.Popen(
        [sys.executable, "-B", "-m", "fullmag.analysis.textures.live",
         "--serve", str(tmp_path), str(2 * 1024**3)],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        text=True, env=env,
    )
    state = None
    try:
        for i in range(3):
            snapshot = {
                "kind": "active_session_snapshot", "session_id": "test", "session_epoch": 1,
                "monitor_id": "monitor", "object_id": "film", "plane": "xy", "layer": 0,
                "grid": {"nx": 24, "ny": 24, "nz": 1},
                "cell_size_m": list(case.cell_size_m), "origin_m": list(case.origin_m),
                "periodic_axes": [True, True], "object_is_full_grid": True,
                "time_kind": "physical_s", "time_s": i * 4e-13, "step": i * 4,
                "latest_magnetization": np.roll(case.magnetization, i * 3, axis=1).ravel().tolist(),
                "texture_family": "skyrmion", "storage_policy": "tracks",
            }
            expected = process_live_frame(snapshot, state, analysis_id="a", sequence=i)
            (tmp_path / "request.json").write_text(json.dumps({
                "snapshot": snapshot, "state": state, "analysis_id": "a", "sequence": i,
            }))
            process.stdin.write("process\n")
            process.stdin.flush()
            assert select.select([process.stdout], [], [], 30)[0], "worker did not reply"
            assert process.stdout.readline().strip() == "FULLMAG_TEXTURE_WORKER_OK"
            actual = json.loads((tmp_path / "output.json").read_text())
            assert actual == json.loads(json.dumps(expected, allow_nan=False))
            state = actual["state"]
    finally:
        process.stdin.close()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        process.stdout.close()
        process.stderr.close()
    assert process.returncode == 0
