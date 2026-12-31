"""Regression tests for the lattice worker's bounded numerical blocks."""
from dataclasses import replace

import numpy as np
import pytest

from fullmag.analysis.textures.sources import import_skyrmion_v1_report
from fullmag.analysis.textures.worker import execute_texture_analysis_job


def test_lattice_worker_exports_real_geometry_and_explicit_k(monkeypatch):
    points = np.array([(x * 50e-9, y * 50e-9) for x in range(4) for y in range(4)])
    source = {"schema": "fullmag.skyrmion.v1", "source": "test", "layer": 0,
              "samples": [{"status": "ok", "time_s": 0.0, "x_m": 0.0, "y_m": 0.0, "q": -1.0}]}
    original = import_skyrmion_v1_report(source)
    frame = original.frame_summaries[0]
    template = original.detections[0]
    detections = tuple(replace(template, detection_id=f"det_{i}", center_m=(float(x), float(y)),
                               center_xyz_m=(float(x), float(y), 0.0)) for i, (x, y) in enumerate(points))
    result_source = replace(original, detections=detections,
                            frame_summaries=(replace(frame, detections=detections),))
    monkeypatch.setattr("fullmag.analysis.textures.sources.import_skyrmion_v1_report",
                        lambda *a, **kw: result_source)
    result = execute_texture_analysis_job({"operation": "lattice", "inline_payload": source,
                                          "parameters": {"k_vectors_rad_m": [[0.0, 0.0], [1e7, 0.0]]}})
    blocks = {block["block_id"]: block for block in result["raw_blocks"]}
    assert result["summary"]["lattice_blocks_schema"] == "lattice_arrays.v1"
    assert result["summary"]["site_count"] == 16
    assert len(result["tracks"]) == len(original.track_ids()) == 1
    assert result["samples"] == [] and result["is_complete"] == original.complete
    assert "psi6_local" not in result["summary"] and "edges" not in result["summary"]
    assert blocks["lattice_psi6"]["shape"] == [16, 2]
    assert blocks["lattice_voronoi_offsets"]["values"][-1] == blocks["lattice_voronoi_vertices_m"]["shape"][0]
    assert blocks["lattice_pair_g"]["shape"] == blocks["lattice_pair_r_m"]["shape"]
    assert blocks["lattice_structure_s"]["values"][0] == pytest.approx(16.0)
    assert blocks["lattice_k_rad_m"]["values"] == [0.0, 0.0, 1e7, 0.0]


def test_lattice_worker_rejects_unbounded_or_nonfinite_k():
    source = {"schema": "fullmag.skyrmion.v1", "source": "test", "layer": 0,
              "samples": [{"status": "ok", "time_s": 0.0, "x_m": 0.0, "y_m": 0.0, "q": -1.0}]}
    for k in ([[0.0, 0.0]] * 1025, [[float("nan"), 0.0]], [[0.0]]):
        with pytest.raises(ValueError):
            execute_texture_analysis_job({"operation": "lattice", "inline_payload": source,
                                          "parameters": {"k_vectors_rad_m": k}})


def test_single_site_reports_unavailable_bond_order():
    source = {"schema": "fullmag.skyrmion.v1", "source": "test", "layer": 0,
              "samples": [{"status": "ok", "time_s": 0.0, "x_m": 0.0, "y_m": 0.0, "q": -1.0}]}
    result = execute_texture_analysis_job({"operation": "lattice", "inline_payload": source})
    assert result["summary"]["resolved_symmetry"] == "chain"
    assert result["summary"]["mean_psi6_abs"] is None
    assert "bond_order" in result["summary"]["lattice_unavailable"]
    assert "lattice_psi6" not in {block["block_id"] for block in result["raw_blocks"]}


def test_pair_normalization_uses_explicit_roi_or_fdm_geometry(monkeypatch):
    from fullmag.analysis.textures.lattice import analyze_lattice

    source = {"schema": "fullmag.skyrmion.v1", "source": "test", "layer": 0,
              "samples": [{"status": "ok", "time_s": 0.0, "x_m": 0.0, "y_m": 0.0, "q": -1.0}]}
    original = import_skyrmion_v1_report(source)
    frame, template = original.frame_summaries[0], original.detections[0]
    points = [(2e-6 + i * 20e-9, -1e-6 + j * 20e-9) for i in range(4) for j in range(4)]
    detections = tuple(replace(template, detection_id=f"det_{i}", center_m=(x, y),
                               center_xyz_m=(x, y, 0.0)) for i, (x, y) in enumerate(points))
    result_source = replace(original, detections=detections,
                            frame_summaries=(replace(frame, detections=detections),))
    captured = []
    def inspect_config(*args, **kwargs):
        captured.append(kwargs["config"])
        return analyze_lattice(*args, **kwargs)
    monkeypatch.setattr("fullmag.analysis.textures.lattice.analyze_lattice", inspect_config)
    support = replace(original.support, origin_m=(2e-6, -1e-6, 0.0),
                      grid_shape_uv=(100, 100), cell_size_uv_m=(10e-9, 10e-9))
    monkeypatch.setattr("fullmag.analysis.textures.sources.import_skyrmion_v1_report",
                        lambda *a, **kw: replace(result_source, support=support))
    spec = {"operation": "lattice", "inline_payload": source}
    result = execute_texture_analysis_job(spec)
    assert result["summary"]["lattice_pair_normalization"] == "fdm_grid_rectangle"
    assert np.allclose(captured[-1].bounds_m, ((2e-6, 3e-6), (-1e-6, 0.0)), atol=1e-20)
    support = replace(support, roi_bounds_uv_m=(2.0e-6, 2.5e-6, -1e-6, -0.5e-6),
                      active_mask=np.array([[True, False]]))
    result = execute_texture_analysis_job(spec)
    assert result["summary"]["lattice_pair_normalization"] == "roi_rectangle_ignores_mask"
    assert np.allclose(captured[-1].bounds_m, ((2e-6, 2.5e-6), (-1e-6, -0.5e-6)), atol=1e-20)
    support = replace(support, roi_bounds_uv_m=None, active_mask=None,
                      periodic_axes=(True, False), period_vectors_uv_m=((1e-6, 0.0), None))
    result = execute_texture_analysis_job(spec)
    assert captured[-1].period_vectors_m == [(1e-6, 0.0), (0.0, 1e-6)]
    assert result["summary"]["lattice_pair_normalization"] == "fdm_grid_rectangle"
    support = replace(support, period_vectors_uv_m=((1e-6, 1e-7), None))
    result = execute_texture_analysis_job(spec)
    assert result["summary"]["lattice_pair_normalization"] == "unsupported_oblique_periodic_strip"
    assert "lattice_pair_g" not in {block["block_id"] for block in result["raw_blocks"]}
    support = replace(support, grid_shape_uv=None, cell_size_uv_m=None)
    with pytest.raises(ValueError, match="lattice_period_geometry"):
        execute_texture_analysis_job(spec)
    support = replace(support, roi_bounds_uv_m=(2e-6, 2.5e-6, -1e-6, -0.5e-6))
    with pytest.raises(ValueError, match="lattice_period_roi"):
        execute_texture_analysis_job(spec)
