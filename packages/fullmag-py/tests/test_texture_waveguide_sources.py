"""Exercise measured control pairs through native structured Zarr field stores."""

from __future__ import annotations

import json
from pathlib import Path
import sys

import numpy as np
import pytest
import zarr

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures.magnetic_textures.generate import make_multi_skyrmion_plane
from fullmag.analysis.textures.transport import PolylineWaveguide
from fullmag.analysis.textures.waveguide_sources import _section_geometry
from fullmag.analysis.textures.worker import execute_texture_analysis_job


def _write_native(path: Path, case: str, *, v3: bool = False) -> None:
    nt, nx, ny, nz = 16, 120, 40, 1
    dx = dy = dz = 2e-9
    dt = 4e-12
    times = (np.arange(nt) * dt).tolist()
    frequency = 1 / (nt * dt)
    frames = []
    x = (np.arange(nx) + 0.5) * dx
    for i, t in enumerate(times):
        if case in ("W2", "W3", "W4", "W5"):
            shift = ({"W2": -0.07e-9, "W3": 0.0, "W4": 0.22e-9, "W5": -0.22e-9}[case]) * i
            m = make_multi_skyrmion_plane([(120e-9 + shift, 40e-9)], nu=nx, nv=ny,
                                           du=dx, dv=dy, radius_m=11e-9, wall_width_m=3.5e-9)
        else:
            m = np.zeros((ny, nx, 3))
            m[..., 2] = 1
        if case in ("W1", "W3", "W4", "W5"):
            wave = 0.015 * (np.sin(2 * np.pi * frequency * t - 40e6 * x) - np.sin(-40e6 * x))
            m[..., 0] += wave[None, :]
            m /= np.linalg.norm(m, axis=-1, keepdims=True)
        frames.append(m.reshape(-1, 3).T.reshape(-1))
    data = np.asarray(frames, dtype="<f8")
    attrs = {"dimension_order": ["sample", "value"], "storage_layout": "soa_component_major",
             "component_count": 3, "component_order": ["x", "y", "z"],
             "grid_cells": [nx, ny, nz], "cell_size_m": [dx, dy, dz], "origin_m": [0., 0., 0.],
             "time_s": times, "time_kind": "physical_s", "stage_id": "propagate",
             "provenance": {"layout": {"backend": "fdm", "grid_cells": [nx, ny, nz],
                 "cell_size": [dx, dy, dz], "origin_m": [0., 0., 0.],
                 "magnetic_object_id": "film", "periodic_axes": [False, False, False],
                 "active_mask_lsb0": None}}}
    if not v3:
        root = zarr.open_group(str(path), mode="w")
        arr = root.create_dataset("stages/propagate/fields/m", data=data, chunks=(1, data.shape[1]))
        arr.attrs.update(attrs)
        return
    path.mkdir()
    for folder in (path, path / "stages", path / "stages" / "propagate", path / "stages" / "propagate" / "fields"):
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "zarr.json").write_text(json.dumps({"zarr_format": 3, "node_type": "group", "attributes": {}}))
    folder = path / "stages" / "propagate" / "fields" / "m"
    folder.mkdir()
    (folder / "zarr.json").write_text(json.dumps({
        "zarr_format": 3, "node_type": "array", "shape": list(data.shape), "data_type": "float64",
        "chunk_grid": {"name": "regular", "configuration": {"chunk_shape": [1, data.shape[1]]}},
        "chunk_key_encoding": {"name": "default", "configuration": {"separator": "/"}},
        "fill_value": 0.0, "codecs": [{"name": "bytes", "configuration": {"endian": "little"}}],
        "attributes": attrs,
    }))
    for i, row in enumerate(data):
        chunk = folder / "c" / str(i) / "0"
        chunk.parent.mkdir(parents=True)
        chunk.write_bytes(row.tobytes())


def _job(source: Path, ref: Path, source_case: str, ref_case: str) -> dict:
    return {"operation": "waveguide", "source_path": str(source), "stage_id": "propagate",
            "reference_path": str(ref), "reference_stage_id": "propagate",
            "support": {"plane": "xy"}, "parameters": {
                "waveguide": {"kind": "straight", "origin_m": [0, 40e-9], "direction": [1, 0],
                              "length_m": 240e-9, "width_m": 68e-9},
                "protocol": {"source_case": source_case, "reference_case": ref_case,
                             "reference_has_matching_pinning_trap": True},
                "waveguide_probes": {"left_s_m": [20e-9, 35e-9, 50e-9],
                                     "right_s_m": [190e-9, 205e-9, 220e-9],
                                     "transverse_samples": 30, "equilibrium_frame_index": 0,
                                     "reference_equilibrium_frame_index": 0, "component": "x",
                                     "full_grid_is_waveguide": True}}}


@pytest.mark.parametrize("v3", [False, True])
def test_measured_motion_and_scattering_from_native_zarr(tmp_path: Path, v3: bool) -> None:
    paths = {case: tmp_path / f"{case}.zarr" for case in ("W1", "W2", "W3", "W4")}
    for case, path in paths.items():
        _write_native(path, case, v3=v3)
    motion = execute_texture_analysis_job(_job(paths["W4"], paths["W2"], "W4", "W2"))
    alignment = motion["summary"]["control_alignment"]
    assert alignment["present_cases"] == ["W2", "W4"]
    assert len(alignment["net_wave_displacement_s_m"]) >= 8
    assert alignment["wave_arrival_time_s"] is None
    assert not alignment["magnonic_force_attributed"]
    assert abs(alignment["net_wave_displacement_s_m"][-1]) > 1e-9
    assert motion["summary"]["protocol_provenance"]["source_probes"]["basis"] == "analytic_transverse"
    job = _job(paths["W3"], paths["W1"], "W3", "W1")
    job["parameters"]["scattering_from_probes"] = {
        "branches": [{"branch_id": "n0", "k_plus_flux_rad_m": 40e6, "k_minus_flux_rad_m": -40e6}],
        "target_frequencies_hz": [1 / (16 * 4e-12)],
    }
    scatter = execute_texture_analysis_job(job)["summary"]["scattering"]
    assert scatter is not None
    assert scatter["quality_codes"] == ["ok"]
    assert scatter["t_amplitudes"][0][0]["real"] is not None
    assert not scatter["absorption_identifiable"]
    if v3:
        job["parameters"]["waveguide"] = {
            "kind": "polyline", "centerline_points_m": [[0, 40e-9], [120e-9, 40e-9], [240e-9, 42e-9]],
            "width_m": 68e-9,
        }
        curved = execute_texture_analysis_job(job)["summary"]
        assert curved["scattering"] is None
        assert "curved_guide_dispersion_not_qualified" in curved["warnings"]
    json.dumps(motion, allow_nan=False)


def test_polyline_sections_and_reference_guards(tmp_path: Path) -> None:
    guide = PolylineWaveguide(((0., 0.), (100e-9, 0.), (100e-9, 100e-9)), 20e-9)
    xy = _section_geometry(guide, np.array([50e-9, 150e-9]), np.array([-5e-9, 5e-9]))
    np.testing.assert_allclose(xy[0], [[50e-9, -5e-9], [50e-9, 5e-9]], atol=1e-20)
    np.testing.assert_allclose(xy[1], [[105e-9, 50e-9], [95e-9, 50e-9]], atol=1e-20)
    with pytest.raises(ValueError, match="corner"):
        _section_geometry(guide, np.array([100e-9]), np.array([0.]))
    path = tmp_path / "W1.zarr"
    _write_native(path, "W1")
    job = _job(path, path, "W1", "W0")
    with pytest.raises(ValueError, match="distinct"):
        execute_texture_analysis_job(job)
    job["reference_path"] = "../outside.zarr"
    with pytest.raises(ValueError, match="authorized"):
        execute_texture_analysis_job(job)


def test_reversed_incidence_keeps_lab_axis_and_uses_right_port(tmp_path: Path) -> None:
    paths = {case: tmp_path / f"{case}.zarr" for case in ("W0", "W1", "W2", "W5")}
    for case, path in paths.items():
        _write_native(path, case)
    reversed_run = execute_texture_analysis_job(_job(paths["W5"], paths["W2"], "W5", "W2"))["summary"]
    measured = reversed_run["protocol_provenance"]
    assert measured["incident_port"] == "right"
    assert measured["incident_probe_s_m"] == 190e-9
    aligned = reversed_run["control_alignment"]
    assert aligned["net_wave_displacement_s_m"][-1] < -1e-9
    assert not aligned["magnonic_force_attributed"]
    baseline = execute_texture_analysis_job(_job(paths["W1"], paths["W0"], "W1", "W0"))["summary"]
    assert baseline["protocol_provenance"]["incident_probe_s_m"] == 50e-9
    assert baseline["control_alignment"]["present_cases"] == ["W0", "W1"]
    assert np.ptp(baseline["control_alignment"]["background_subtracted_incident"]) > 0
