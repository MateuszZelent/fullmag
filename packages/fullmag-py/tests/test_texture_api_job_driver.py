"""Exercise the API subprocess boundary with physical and deliberately invalid inputs."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys

import numpy as np
import pytest

from fixtures.magnetic_textures.generate import make_multi_skyrmion_plane


ROOT = Path(__file__).resolve().parents[3]
DRIVERS = ROOT / "crates/fullmag-api/src/analysis/texture_jobs.rs"
FEGE = ROOT / "public_docs/site/_static/tutorials/skyrmion-fege/fig3_5.skyrmion.json"


def _invoke(tmp_path, *, operation="track", failure=None, **options):
    source = DRIVERS.read_text(encoding="utf-8")
    driver = re.search(r'const TEXTURE_JOB_PYTHON_DRIVER: &str = r#"(.*?)"#;', source, re.S)
    assert driver is not None
    request = tmp_path / "request.json"
    result = tmp_path / (operation + ".json")
    request.write_text(json.dumps({
        "job_id": "test", "cache_key": "test", "operation": operation,
        "max_memory_bytes": 2 << 30, "parameters": {}, "support": None,
        "source_path": None, "inline_payload": None, "stage_id": None, "dataset_id": None,
        "object_id": None, "phasor_convention": "exp_plus_i_omega_t", **options,
    }, allow_nan=False), encoding="utf-8")
    env = dict(os.environ, PYTHONPATH=str(ROOT / "packages/fullmag-py/src"),
               OPENBLAS_NUM_THREADS="1", MKL_NUM_THREADS="1", OMP_NUM_THREADS="1")
    proc = subprocess.run([sys.executable, "-B", "-c", driver[1], request, result],
                          env=env, text=True, capture_output=True, timeout=60, cwd=tmp_path)
    if failure:
        assert proc.returncode != 0 and failure in proc.stderr, proc.stderr
        assert not result.exists()
        return None
    assert proc.returncode == 0, proc.stderr
    data = json.loads(result.read_text(encoding="utf-8"))
    assert data["operation"] == operation and data["ok"]
    return data


def _snapshot(m):
    return dict(kind="active_session_snapshot", session_id="scope", session_epoch=12,
                scene_revision=5, field_revision=8, step=42, time_s=1.5e-9,
                time_kind="physical_s", plane="xy", layer=0, object_id="nanotrack",
                grid=dict(nx=m.shape[1], ny=m.shape[0], nz=1),
                cell_size_m=[2e-9, 2e-9, 1e-9], origin_m=[0., 0., 0.],
                periodic_axes=[False, False], active_mask=[True] * (m.size // 3),
                latest_magnetization=m.ravel().tolist())


@pytest.mark.parametrize("polarity", [-1, 1])
def test_uniform_snapshot_is_empty_not_a_fitted_core(tmp_path, polarity):
    field = np.zeros((32, 54, 3))
    field[..., 2] = polarity
    data = _invoke(tmp_path, inline_payload=_snapshot(field), object_id="nanotrack")
    assert data["detection_count"] == 0
    assert data["samples"] == data["tracks"] == []
    assert data["manifest"]["support"]["object_id"] == "nanotrack"
    assert data["recorded_sample_count"] == 1 and data["is_complete"]


def test_live_review_identity_survives_scene_metadata_but_not_field_changes(tmp_path):
    field = make_multi_skyrmion_plane(
        [(30e-9, 36e-9), (114e-9, 36e-9)], nu=72, nv=36,
        du=2e-9, dv=2e-9, radius_m=11e-9, wall_width_m=3e-9)
    original = dict(_snapshot(field), mesh_revision=3)

    def identifiers(label, **overrides):
        directory = tmp_path / label
        directory.mkdir()
        result = _invoke(directory, inline_payload={**original, **overrides},
                         object_id="nanotrack", cache_key=label,
                         support={"plane": "xy", "slice_mode": "layer_index", "layer_index": 0})
        assert len(result["samples"]) == 2
        return {(s["track_id"], s["segment_id"], s["frame_id"]) for s in result["samples"]}

    first = identifiers("initial")
    assert identifiers("save_review", scene_revision=6) == first
    assert identifiers("new_field", field_revision=9) != first
    assert identifiers("new_mesh", mesh_revision=4) != first
    assert identifiers("new_session", session_epoch=13) != first
    changed = field.copy()
    changed[0, 0] = [0.0, 0.1, np.sqrt(0.99)]
    assert identifiers("edited_field", latest_magnetization=changed.ravel().tolist()) != first


def test_two_cores_at_physical_source_time(tmp_path):
    field = make_multi_skyrmion_plane(
        [(30e-9, 36e-9), (114e-9, 36e-9)], nu=72, nv=36,
        du=2e-9, dv=2e-9, radius_m=11e-9, wall_width_m=3e-9)
    data = _invoke(tmp_path, inline_payload=_snapshot(field), object_id="nanotrack",
                   support={"plane": "xy", "slice_mode": "layer_index", "layer_index": 0})
    assert data["detection_count"] == len(data["tracks"]) == len(data["samples"]) == 2
    assert [s["source_time_s"] for s in data["samples"]] == [1.5e-9] * 2
    assert sorted(s["unwrapped_m"][0] for s in data["samples"]) == pytest.approx([30e-9, 114e-9], abs=1e-9)


def test_missing_modes_and_short_signals_are_not_replaced(tmp_path):
    data = _invoke(tmp_path, operation="classify_modes", source_path=str(FEGE))
    assert len(data["samples"]) == 151 and not data.get("mode_classification")
    assert any("insufficient_reference" in w for w in data["warnings"])
    first = json.loads(FEGE.read_text(encoding="utf-8"))["samples"][0]
    assert data["samples"][0]["q_local"] == pytest.approx(first["q"])
    assert data["samples"][0]["radius_m"] is None
    _invoke(tmp_path, operation="bicoherence_3ms", failure="ERR_CODE:insufficient_sampling",
            inline_payload={"schema_version": "fullmag.skyrmion.v1",
                            "samples": [dict(time_s=i * 1e-9, x_m=i * 1e-9, y_m=0.) for i in range(3)]})
