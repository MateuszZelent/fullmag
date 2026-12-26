"""Regression checks for joining the two physical stages of the FeGe example."""

import json
from pathlib import Path
import runpy

import numpy as np
import pytest
import zarr

SCRIPT = Path(__file__).resolve().parents[3] / "examples" / "analyze_skyrmion_fege.py"


def write_stage(root, name, times, energy_times):
    path = root / "main.zarr" / "stages" / f"stage_0000_{name}"
    group = zarr.open_group(str(path), mode="w")
    (path / "manifest.json").write_text(json.dumps({"stage_id": name, "complete": True}))
    field = group.create_dataset("fields/m", shape=(len(times), 12), dtype="f8")
    field[:] = np.tile([0., 0., 1.], (len(times), 4))
    field.attrs.update({
        "quantity": "m", "storage_layout": "aos_interleaved", "component_count": 3,
        "component_order": "xyz", "grid_cells": [2, 2, 1], "cell_size_m": [5e-9] * 3,
        "time_s": times,
    })
    table = group.create_dataset("table", shape=(len(energy_times), 2), dtype="f8")
    table.attrs["quantities"] = ["t", "e_total"]
    table[:] = np.column_stack((energy_times, np.arange(len(energy_times)) + 1.0))
    return path


@pytest.mark.parametrize("offset", [0.0, 5e-9])
def test_report_joins_pulse_and_free_without_bridging_energy_gaps(tmp_path, offset):
    analyze = runpy.run_path(str(SCRIPT))["analyze"]
    write_stage(tmp_path, "pulse", [0., 2e-9, 5e-9], [0., 3e-9, 5e-9])
    path = write_stage(tmp_path, "free", [offset, offset + 1e-8], [offset, offset + 1e-8])
    samples = analyze(tmp_path)["samples"]
    assert [row["time_s"] for row in samples] == pytest.approx([0., 2e-9, 5e-9, 15e-9], abs=1e-18)
    assert [row["energy_J"] for row in samples] == [1., None, 3., 2.]
    assert all(row["status"] == "topology_lost" for row in samples)
    (path / "manifest.json").write_text(json.dumps({"stage_id": "free", "complete": False}))
    with pytest.raises(ValueError, match="incomplete"):
        analyze(tmp_path)


def test_report_rejects_a_core_touching_the_periodic_cut(tmp_path):
    analyze = runpy.run_path(str(SCRIPT))["analyze"]
    pulse = write_stage(tmp_path, "pulse", [0., 5e-9], [0., 5e-9])
    write_stage(tmp_path, "free", [0., 1e-8], [0., 1e-8])
    zarr.open_array(str(pulse / "fields/m"), mode="r+")[0, 2] = -1.
    with pytest.raises(ValueError, match="periodic seam"):
        analyze(tmp_path)


def test_report_rejects_a_discontinuous_handoff(tmp_path):
    analyze = runpy.run_path(str(SCRIPT))["analyze"]
    write_stage(tmp_path, "pulse", [0., 5e-9], [0., 5e-9])
    free = write_stage(tmp_path, "free", [0., 1e-8], [0., 1e-8])
    zarr.open_array(str(free / "fields/m"), mode="r+")[0, 0] = 0.3
    with pytest.raises(ValueError, match="switch-off"):
        analyze(tmp_path)


@pytest.mark.parametrize(("filename", "key"), [
    ("metadata.json", "artifact_layout"), ("solver/m_final.json", "layout"),
])
def test_report_reads_the_run_artifact_layout(tmp_path, filename, key):
    analyze = runpy.run_path(str(SCRIPT))["analyze"]
    for name in ("pulse", "free"):
        path = write_stage(tmp_path, name, [0., 5e-9, 10e-9] if name == "free" else [0., 5e-9], [0., 5e-9])
        attrs = zarr.open_array(str(path / "fields/m"), mode="r+").attrs
        del attrs["grid_cells"]
        del attrs["cell_size_m"]
        attrs["provenance"] = {"problem_name": "skyrmion_fege"}
    (tmp_path / filename).parent.mkdir(exist_ok=True)
    (tmp_path / filename).write_text(json.dumps({key: {
        "backend": "fdm", "grid_cells": [2, 2, 1], "cell_size": [5e-9] * 3,
    }}))
    assert len(analyze(tmp_path)["samples"]) == 4


def test_report_never_splices_two_incomplete_runs(tmp_path):
    analyze = runpy.run_path(str(SCRIPT))["analyze"]
    write_stage(tmp_path / "run-live-a" / "script-execution-1", "pulse", [0., 5e-9], [0., 5e-9])
    write_stage(tmp_path / "run-live-b" / "script-execution-2", "free", [0., 1e-8], [0., 1e-8])
    with pytest.raises(ValueError, match="different runs"):
        analyze(tmp_path)


def test_report_rejects_missing_switch_off_frame(tmp_path):
    analyze = runpy.run_path(str(SCRIPT))["analyze"]
    write_stage(tmp_path, "pulse", [0., 5e-9], [0., 5e-9])
    write_stage(tmp_path, "free", [6e-9, 15e-9], [6e-9, 15e-9])
    with pytest.raises(ValueError, match="switch-off"):
        analyze(tmp_path)


@pytest.mark.parametrize("direction", [-1, 1])
def test_unwrap_recovers_multiple_seam_crossings_and_velocity(tmp_path, direction):
    analyze = runpy.run_path(str(SCRIPT))["analyze"]
    y, x = np.indices((32, 48)) + 0.5
    phi = np.arctan2(y - 16, x - 24)
    theta = np.pi * np.maximum(0, 1 - np.hypot(y - 16, x - 24) / 10)
    m = np.stack((np.sin(theta)*np.cos(phi), np.sin(theta)*np.sin(phi), np.cos(theta)), -1)
    for name, steps in [("pulse", range(2)), ("free", range(1, 13))]:
        times = [n * 5e-9 for n in steps]
        path = write_stage(tmp_path, name, times, times)
        field = zarr.open_array(str(path / "fields/m"), mode="r+")
        field.resize((len(times), m.size))
        field.attrs["grid_cells"] = [48, 32, 1]
        field[:] = np.array([np.roll(m, direction * n * 9, axis=1).ravel() for n in steps])
    rows = analyze(tmp_path, unwrap_x=True)["samples"]
    assert np.allclose([p["x_m"] * 1e9 for p in rows], 120 + direction * 45 * np.arange(13))
    assert np.allclose([p["q"] for p in rows], -1)
    assert rows[0]["vx_m_s"] is None
    assert np.allclose([p["vx_m_s"] for p in rows[1:]], direction * 9)
