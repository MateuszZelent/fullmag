"""Source-bound non-axisymmetric readout and bicoherence provenance."""
import numpy as np
import pytest
import zarr

from fullmag.analysis.textures.worker import execute_texture_analysis_job
from test_texture_recorded_3ms import make_source


def test_recorded_readout_uses_selected_cells_without_symmetry_claim(tmp_path):
    job = make_source(tmp_path)
    params = job["parameters"]
    del params["recorded_3ms"]
    # One cell on the right of the core, with a vector weight.
    params["recorded_readout"] = {"cell_indices_yx": [[16, 21]], "readout_weights": [[1., 0., 0.]]}
    out = execute_texture_analysis_job(job)
    evidence = out["summary"]["bicoherence_evidence"]
    assert evidence["signal_kind"] == "recorded_readout"
    assert evidence["source_binding_verified"]
    assert not evidence["axisymmetric_symmetry_verified"]
    assert not evidence.get("sampled_axisymmetry_screen_passed", False)
    assert not any(c["confirmed_3ms"] for c in out["bicoherence_3ms"]["detected_channels"])
    assert evidence["recorded_source"]["cell_indices_yx"] == [[16, 21]]
    assert evidence["recorded_source"]["readout_weights"] == [[1., 0., 0.]]
    assert evidence["recorded_source"]["source_content_hash"]
    assert evidence["recorded_source"]["drive"]["spatial_rank"] == 1
    assert "reference_radial_rms" not in evidence["recorded_source"]


@pytest.mark.parametrize("conflict", ["recorded_3ms", "signal", "drive_signal", "drive_evidence",
                                     "mode_evidence", "mode_m_by_frequency_hz", "axisymmetric_symmetry_verified"])
def test_readout_rejects_mixed_evidence(tmp_path, conflict):
    job = make_source(tmp_path)
    params = job["parameters"]
    original = params.pop("recorded_3ms")
    params["recorded_readout"] = {"cell_indices_yx": [[16, 21]], "readout_weights": [[1., 0., 0.]]}
    params[conflict] = original if conflict == "recorded_3ms" else False
    with pytest.raises(ValueError, match="cannot be combined"):
        execute_texture_analysis_job(job)


@pytest.mark.parametrize("kind", ["track_x", "track_y", "supplied_signal", "recorded_3ms"])
def test_signal_kind_is_explicit(tmp_path, kind):
    job = make_source(tmp_path)
    params = job["parameters"]
    if kind != "recorded_3ms":
        del params["recorded_3ms"]
        params["coordinate"] = "y" if kind == "track_y" else "x"
        if kind == "supplied_signal":
            params["signal"] = np.sin(np.arange(512) * .17).tolist()
    out = execute_texture_analysis_job(job)
    assert out["summary"]["bicoherence_evidence"]["signal_kind"] == kind


def test_recorded_readout_rejects_invalid_selection_and_drive(tmp_path):
    job = make_source(tmp_path, change="drive_clock")
    params = job["parameters"]
    del params["recorded_3ms"]
    params["recorded_readout"] = {"cell_indices_yx": [[16, 21]], "readout_weights": [[1., 0., 0.]]}
    with pytest.raises(ValueError, match="timestamps"):
        execute_texture_analysis_job(job)
    from fullmag.analysis.textures.recorded_3ms import _indices, _readout_weights
    mask = np.ones((3, 3), dtype=bool)
    for indices in ([], [[0, 0], [0, 0]], [[-1, 0]], [[3, 0]], [[True, 0]], [[0, 0]] * 257):
        with pytest.raises(ValueError):
            _indices(indices, mask.shape, mask, min_cells=1)
    mask[0, 0] = False
    with pytest.raises(ValueError):
        _indices([[0, 0]], mask.shape, mask, min_cells=1)
    for weights in ([[0., 0., 0.]], [[float("nan"), 0., 1.]], [[1., 2.]], [[True, 0., 0.]]):
        with pytest.raises(ValueError):
            _readout_weights(weights, 1)


def test_readout_accepts_rectangular_cells_without_relaxing_source_or_clock():
    from types import SimpleNamespace as NS
    from fullmag.analysis.textures.recorded_3ms import _recorded_fields
    support = NS(object_id="film", discretization="fdm", plane="xy", orientation_sign=1,
                 u_axis=(1., 0., 0.), v_axis=(0., 1., 0.), periodic_axes=(False, False),
                 roi_bounds_uv_m=None, grid_shape_uv=(5, 4), cell_size_uv_m=(1e-9, 2e-9),
                 active_mask=np.ones((4, 5), dtype=bool), space_fingerprint=lambda: "space")
    source = NS(source_kind="zarr", source_id="source", content_hash="a"*64,
                manifest_meta={"fdm_support": {"object_id": "film", "ownership": "source",
                                                "mask": "source", "periodicity": "source"}})
    frames = [NS(sequence=i, frame_id=f"frame{i}", quality="ok", object_id="film",
                 time_s=i*1e-12, time_kind="physical_s") for i in range(128)]
    track = [NS(sequence=i, frame_id=f"frame{i}", quality="ok", object_id="film",
                time_s=i*1e-12, track_id="track", wrapped_m=(0., 0.)) for i in range(128)]
    result = NS(source=source, support=support, frame_summaries=frames, complete=True, gaps=[])
    stream = NS(source=source, support=support, frame_count=128)
    options = {"cell_indices_yx": [[1, 2]], "readout_weights": [[1., 0., 0.]]}
    _, _, indices, _, times, _ = _recorded_fields(
        options, result, stream, track, min_cells=1, require_square_cells=False)
    assert indices.tolist() == [[1, 2]] and len(times) == 128
    with pytest.raises(ValueError, match="square-cell"):
        _recorded_fields(options, result, stream, track, min_cells=1)
    stream.source = NS(source_id="source", content_hash="b"*64)
    with pytest.raises(ValueError, match="source_mismatch"):
        _recorded_fields(options, result, stream, track, min_cells=1, require_square_cells=False)
