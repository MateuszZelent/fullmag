"""Recorded FDM modes use the tracked field, its physical clock and geometry."""
from dataclasses import replace

import numpy as np
import pytest

from fullmag.analysis.textures.models import TextureFrameResultV1, TextureResultV1, TextureTrackSampleV1
from fullmag.analysis.textures.recorded_fdm_modes import reconstruct_recorded_fdm_modes
from fullmag.analysis.textures.sources import TextureFrameStream, open_texture_frames_from_array


def fixture_history():
    n, ny, nx = 61, 25, 27
    t = np.arange(n) * 1e-12
    x = np.arange(nx)[None, :]
    y = np.arange(ny)[:, None]
    a = 0.008 * np.cos(x / 4) * np.ones((ny, 1))
    b = 0.006 * np.sin(y / 4) * np.ones((1, nx))
    f = [100e9, 160e9]
    phase = 2 * np.pi * t[:, None] * np.asarray(f)[None, :]
    mx = a * np.cos(phase[:, 0, None, None]) + b * np.sin(phase[:, 0, None, None])
    my = 0.004 * np.cos(phase[:, 1, None, None]) * np.ones((1, ny, nx))
    m = np.stack((mx, my, np.sqrt(1 - mx * mx - my * my)), axis=-1)
    original = open_texture_frames_from_array(m, times_s=t, cell_size_m=(2e-9, 3e-9, 1e-9),
                                               origin_m=(4e-9, -5e-9, 0), object_id="mag")
    source = replace(original.source, source_kind="zarr", manifest_meta={"fdm_support": {
        "object_id": "mag", "ownership": "source", "mask": "source", "periodicity": "source"}})
    stream = TextureFrameStream(source, original.support, n, original._factory)
    frames = list(stream)
    summaries = tuple(TextureFrameResultV1(frame_id=f.frame_id, sequence=f.sequence, time_s=f.source_time_s,
        time_kind=f.time_kind, object_id="mag", scene_class="localized_textures",
        q_total=None, q_assigned=None, q_unassigned_residual=None, total_area_m2=0,
        assigned_area_m2=0, unassigned_area_m2=0, detections=()) for f in frames)
    track = TextureTrackSampleV1(analysis_id="a", track_id="core", segment_id="s",
        frame_id=frames[0].frame_id, sequence=0, time_s=0, object_id="mag",
        detection_id=None, texture_class="skyrmion", wrapped_m=(30e-9, 30e-9),
        unwrapped_m=(30e-9, 30e-9))
    result = TextureResultV1(source=source, support=stream.support, frame_summaries=summaries, tracks=(track,))
    return stream, result, f, a, b


@pytest.mark.parametrize("convention,sign", [("exp_plus_i_omega_t", -1), ("exp_minus_i_omega_t", 1)])
def test_joint_phasors_and_geometry(convention, sign):
    stream, result, f, a, b = fixture_history()
    fit = reconstruct_recorded_fdm_modes({"frequencies_hz": f, "equilibrium_frame_index": 0},
                                          result, stream, phasor_convention=convention)
    np.testing.assert_allclose(fit.modes[0].mode_field[..., 0], a + sign * 1j * b, atol=1e-11)
    np.testing.assert_allclose(fit.modes[1].mode_field[..., 1], 0.004, atol=1e-11)
    np.testing.assert_allclose(fit.x_coords_m[0], 5e-9)
    np.testing.assert_allclose(fit.y_coords_m[0], -3.5e-9)
    assert fit.modes[0].source_kind == "phase_reconstruction"
    assert fit.provenance["explained_dynamic_fraction"] > 0.99
    assert not fit.provenance["reference_is_verified_equilibrium"]


@pytest.mark.parametrize("options,match", [
    ({"frequencies_hz": [100e9, 100e9], "equilibrium_frame_index": 0}, "unique"),
    ({"frequencies_hz": [900e9], "equilibrium_frame_index": 0}, "insufficient_sampling"),
    ({"frequencies_hz": [100e9, 105e9], "equilibrium_frame_index": 0}, "insufficient_resolution"),
    ({"frequencies_hz": [100e9], "equilibrium_frame_index": True}, "nonnegative"),
    ({"frequencies_hz": [100e9], "equilibrium_frame_index": 61}, "insufficient_sampling"),
])
def test_bad_request_rejected(options, match):
    stream, result, *_ = fixture_history()
    with pytest.raises(ValueError, match=match):
        reconstruct_recorded_fdm_modes(options, result, stream, phasor_convention="exp_plus_i_omega_t")


def test_source_and_clock_must_match():
    stream, result, f, *_ = fixture_history()
    options = {"frequencies_hz": f, "equilibrium_frame_index": 0}
    bad = replace(result, source=replace(result.source, content_hash="different"))
    with pytest.raises(ValueError, match="source_mismatch"):
        reconstruct_recorded_fdm_modes(options, bad, stream, phasor_convention="exp_plus_i_omega_t")
    bad = replace(result, frame_summaries=(replace(result.frame_summaries[0], time_kind="assumed_1ps"),
                                           *result.frame_summaries[1:]))
    with pytest.raises(ValueError, match="synthetic"):
        reconstruct_recorded_fdm_modes(options, bad, stream, phasor_convention="exp_plus_i_omega_t")


def test_worker_uses_tracked_reference_without_json_fields(monkeypatch, tmp_path):
    from fullmag.analysis.textures import worker
    stream, result, f, *_ = fixture_history()
    monkeypatch.setattr(worker, "open_textures", lambda *args, **kwargs: result)
    monkeypatch.setattr(worker, "open_texture_source", lambda *args, **kwargs: stream)
    out = worker.execute_texture_analysis_job({
        "operation": "classify_modes", "source_path": str(tmp_path / "source.zarr"),
        "parameters": {"track_id": "core", "recorded_modes": {"frequencies_hz": f, "equilibrium_frame_index": 0},
                       "classifier_config": {"n_r": 32, "n_phi": 64, "m_max": 3}},
    })
    assert out["mode_classification"]["modes"][0]["source_kind"] == "phase_reconstruction"
    assert out["summary"]["recorded_modes"]["equilibrium_frame_id"] == result.frame_summaries[0].frame_id
    with pytest.raises(ValueError, match="frame_id"):
        worker.execute_texture_analysis_job({
            "operation": "classify_modes", "source_path": str(tmp_path / "source.zarr"),
            "parameters": {"track_id": "core", "frame_id": "wrong",
                           "recorded_modes": {"frequencies_hz": f, "equilibrium_frame_index": 0}},
        })


def test_unverified_geometry_and_flat_signal_rejected():
    stream, result, f, *_ = fixture_history()
    opts = {"frequencies_hz": f, "equilibrium_frame_index": 0}
    bad_source = replace(stream.source, manifest_meta={})
    with pytest.raises(ValueError, match="unverified_support"):
        reconstruct_recorded_fdm_modes(opts, result, replace(stream, source=bad_source),
                                        phasor_convention="exp_plus_i_omega_t")

    frames = list(stream)
    flat = [replace(frame, magnetization=frames[0].magnetization) for frame in frames]
    with pytest.raises(ValueError, match="insufficient_signal"):
        reconstruct_recorded_fdm_modes(opts, result, replace(stream, _factory=lambda: iter(flat)),
                                        phasor_convention="exp_plus_i_omega_t")


def test_periodic_ring_requires_explicit_contained_aperture():
    from fullmag.analysis.textures.worker import _classify_modes
    stream, result, f, *_ = fixture_history()
    fit = reconstruct_recorded_fdm_modes({"frequencies_hz": f, "equilibrium_frame_index": 0},
                                          result, stream, phasor_convention="exp_plus_i_omega_t")
    fit.provenance["periodic_axes"] = [True, False]
    params = {"track_id": "core", "frame_id": fit.equilibrium_frame_id}
    with pytest.raises(ValueError, match="explicit center and r_max"):
        _classify_modes(params, result, "exp_plus_i_omega_t", "", recorded=fit)
    params["classifier_config"] = {"r_max_m": 100e-9}
    with pytest.raises(ValueError, match="crosses"):
        _classify_modes(params, result, "exp_plus_i_omega_t", "", recorded=fit)


def test_changed_frame_identity_rejected():
    stream, result, f, *_ = fixture_history()
    frames = list(stream)
    frames[3] = replace(frames[3], frame_id="changed")
    with pytest.raises(ValueError, match="source_mismatch"):
        reconstruct_recorded_fdm_modes({"frequencies_hz": f, "equilibrium_frame_index": 0},
            result, replace(stream, _factory=lambda: iter(frames)), phasor_convention="exp_plus_i_omega_t")


def test_incomplete_history_is_not_a_mode_source():
    stream, result, f, *_ = fixture_history()
    with pytest.raises(ValueError, match="incomplete"):
        reconstruct_recorded_fdm_modes({"frequencies_hz": f, "equilibrium_frame_index": 0},
            replace(result, complete=False), stream, phasor_convention="exp_plus_i_omega_t")


def test_recorded_worker_emits_bound_polar_and_radial_blocks(monkeypatch, tmp_path):
    from fullmag.analysis.textures import worker
    stream, result, frequencies, *_ = fixture_history()
    monkeypatch.setattr(worker, "open_textures", lambda *args, **kwargs: result)
    monkeypatch.setattr(worker, "open_texture_source", lambda *args, **kwargs: stream)
    spec = {"operation": "classify_modes", "source_path": str(tmp_path / "source.zarr"),
            "phasor_convention": "exp_plus_i_omega_t",
            "parameters": {"track_id": "core", "recorded_modes": {
                "frequencies_hz": frequencies, "equilibrium_frame_index": 0},
                "classifier_config": {"n_r": 32, "n_phi": 64, "m_max": 3}}}
    out = worker.execute_texture_analysis_job(spec)
    meta = out["summary"]["mode_profiles"]
    assert meta["schema"] == "recorded_mode_profiles.v1"
    assert meta["phasor_convention"] == "exp_plus_i_omega_t"
    assert len(meta["r_m"]) == 32 and len(meta["phi_rad"]) == 64
    blocks = {b["block_id"]: b for b in out["raw_blocks"]}
    mask = blocks[meta["coverage_block"]]
    assert mask["shape"] == [64, 32] and set(mask["values"]) <= {0., 1.}
    assert [m["mode_id"] for m in meta["modes"]] == ["recorded_0", "recorded_1"]
    for entry in meta["modes"]:
        assert blocks[entry["polar_block"]]["shape"] == [64, 32, 3]
        assert blocks[entry["radial_block"]]["shape"] == [32, 2]
        assert np.all(np.isfinite(blocks[entry["polar_block"]]["values"]))
    spec["parameters"]["classifier_config"]["include_profiles"] = False
    assert "mode_profiles" not in worker.execute_texture_analysis_job(spec)["summary"]


def test_recorded_profile_payload_limit(monkeypatch, tmp_path):
    from fullmag.analysis.textures import worker
    stream, result, frequencies, *_ = fixture_history()
    monkeypatch.setattr(worker, "open_textures", lambda *args, **kwargs: result)
    monkeypatch.setattr(worker, "open_texture_source", lambda *args, **kwargs: stream)
    with pytest.raises(ValueError, match="mode_profile_limit"):
        worker.execute_texture_analysis_job({"operation": "classify_modes", "source_path": str(tmp_path/"x.zarr"),
            "parameters": {"track_id": "core", "recorded_modes": {
                "frequencies_hz": frequencies, "equilibrium_frame_index": 0},
                "classifier_config": {"n_r": 512, "n_phi": 1024, "m_max": 3}}})
