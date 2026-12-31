"""Regression tests for measured magnetization and qualified crystal spectra."""
from dataclasses import replace
import math

import numpy as np
import pytest

from fullmag.analysis.textures.collective import CollectiveSpectrumConfig, analyze_collective_modes
from fullmag.analysis.textures.crystal_qualification import qualify_periodic_crystal
from fullmag.analysis.textures.measured_delta_m import measure_delta_m
from fullmag.analysis.textures.sources import open_texture_frames_from_array
from test_texture_domain_diagnostics import result_from_positions


def test_crystal_requires_real_order_pbc_commensurate_k_and_small_motion():
    a = 40e-9
    x, y = np.meshgrid(np.arange(4)*a, np.arange(4)*a)
    ref = np.column_stack((x.ravel(), y.ravel()))
    times = np.arange(32) * 1e-12
    positions = np.broadcast_to(ref, (32, 16, 2)).copy()
    positions[:, :, 0] += 0.02*a*np.sin(2*np.pi*np.arange(32)[:, None]/32)
    positions[:, :, 1] += 0.02*a*np.cos(2*np.pi*np.arange(32)[:, None]/32 + x.ravel()[None, :]/a)
    period = [[4*a, 0], [0, 4*a]]
    primitive = [[a, 0], [0, a]]
    k = [[2*np.pi/(4*a), 0]]
    valid = np.ones(positions.shape[:2], dtype=bool)
    args = dict(periodic_axes=(True, True), period_vectors_m=period, primitive_vectors_m=primitive)
    assert qualify_periodic_crystal(positions, valid, np.asarray(k), **args)["qualified"]
    spec = analyze_collective_modes(positions, times_s=times, k_vectors_rad_m=k,
        config=CollectiveSpectrumConfig(periodic_axes=(True, True), period_vectors_m=period,
                                        crystal_primitive_vectors_m=primitive))
    assert spec.spectrum_kind == "periodic_crystal_dispersion"
    assert spec.metadata["crystal_qualification"]["dimension"] == 2
    assert not qualify_periodic_crystal(positions, valid, np.asarray(k),
        **{**args, "periodic_axes": (True, False)})["qualified"]
    assert not qualify_periodic_crystal(positions, valid, np.asarray([[1e7, 0]]), **args)["qualified"]
    disordered = positions.copy()
    disordered[:, 2, 0] += 0.2*a
    assert not qualify_periodic_crystal(disordered, valid, np.asarray(k), **args)["qualified"]
    large = positions.copy()
    large[:, 2, 0] += 0.3*a*np.sin(2*np.pi*np.arange(32)/32)
    assert not qualify_periodic_crystal(large, valid, np.asarray(k), **args)["qualified"]
    assert not qualify_periodic_crystal(positions, valid, np.asarray(k),
        **{**args, "primitive_vectors_m": None})["qualified"]


def test_periodic_chain_has_one_dimensional_reciprocal_basis():
    a, nt, n = 20e-9, 20, 8
    ref = np.column_stack((np.arange(n)*a, np.zeros(n)))
    p = np.broadcast_to(ref, (nt, n, 2)).copy()
    cfg = CollectiveSpectrumConfig(periodic_axes=(True, False), period_vectors_m=[[n*a, 0], [0, a]],
                                   crystal_primitive_vectors_m=[[a, 0]])
    spec = analyze_collective_modes(p, times_s=np.arange(nt)*1e-12,
                                    k_vectors_rad_m=[[2*np.pi/(n*a), 0]], config=cfg)
    assert spec.spectrum_kind == "periodic_crystal_dispersion"
    assert spec.reciprocal_basis_rad_m.shape == (1, 2)
    assert spec.metadata["crystal_qualification"]["dimension"] == 1


def field_fixture():
    nt, n = 8, 8
    t = np.arange(nt) * 1e-12
    theta = np.arange(nt) * .1
    m = np.zeros((nt, n, n, 3))
    m[..., 0] = np.sin(theta)[:, None, None]
    m[..., 2] = np.cos(theta)[:, None, None]
    stream = open_texture_frames_from_array(m, cell_size_m=(1e-9, 1e-9, 1e-9),
                                           times_s=t, source_label="field", object_id="magnet")
    frames = list(stream)
    xy = np.broadcast_to(np.array([4e-9, 4e-9]), (nt, 1, 2)).copy()
    result = result_from_positions(xy)
    result = replace(result, source=stream.source, support=stream.support,
        frame_summaries=tuple(replace(f, frame_id=raw.frame_id) for f, raw in zip(result.frame_summaries, frames)),
        tracks=tuple(replace(s, frame_id=frames[i].frame_id, object_id="magnet")
                     for i,s in enumerate(result.tracks)))
    return stream, result, m


def test_measured_roi_and_core_delta_m_use_same_spatial_baseline():
    stream, result, m = field_fixture()
    expected = m[:, 0, 0] - m[0, 0, 0]
    for region in ({"kind":"roi", "bounds_uv_m":[0, 8e-9, 0, 8e-9]},
                   {"kind":"cores", "track_ids":["t0"], "radius_m":2.5e-9}):
        values, meta = measure_delta_m(stream, result, {"baseline":"first_frame", "region":region})
        np.testing.assert_allclose(values[:, 0], expected, atol=1e-14)
        assert meta["baseline_source_id"] == stream.source.source_id
        assert meta["coverage_ratio_min"] >= .8


def test_reference_must_be_distinct_and_geometry_complete():
    stream, result, _ = field_fixture()
    options = {"baseline":"reference", "region":{"kind":"roi", "bounds_uv_m":[0, 8e-9, 0, 8e-9]}}
    with pytest.raises(ValueError, match="distinct authorized"):
        measure_delta_m(stream, result, options, reference_stream=stream)
    options["baseline"] = "first_frame"
    options["region"]["bounds_uv_m"] = [-8e-9, 8e-9, 0, 8e-9]
    with pytest.raises(ValueError, match="under_resolved"):
        measure_delta_m(stream, result, options)


def test_worker_measures_field_and_keeps_provenance_and_explicit_array_separate(monkeypatch, tmp_path):
    from fullmag.analysis.textures import worker

    stream, result, _ = field_fixture()
    monkeypatch.setattr(worker, "open_textures", lambda *a, **k: result)
    monkeypatch.setattr(worker, "open_texture_source", lambda *a, **k: stream)
    opts = {"baseline":"first_frame", "region":{"kind":"cores", "track_ids":["t0"], "radius_m":2.5e-9}}
    spec = {"operation":"collective", "source_path":str(tmp_path / "field.zarr"),
            "parameters":{"k_vectors_rad_m":[[1e7,0.]], "delta_m_measurement":opts}}
    out = worker.execute_texture_analysis_job(spec)
    assert out["summary"]["delta_m_measurement"]["source_id"] == stream.source.source_id
    blocks = {b["block_id"]:b for b in out["raw_blocks"]}
    assert blocks["delta_m_measured_components"]["shape"] == [8, 1, 3]
    assert blocks["delta_m_power"]["shape"] == [1, 8]
    assert blocks["delta_m_local_power"]["shape"] == [1, 8]
    spec["parameters"]["peak"] = {"channel":"delta_m", "k_index":0, "frequency_index":1}
    out = worker.execute_texture_analysis_job(spec)
    assert out["summary"]["peak"]["track_ids"] == ["t0"]
    assert np.asarray(out["summary"]["peak"]["amplitudes"]).shape == (1, 3)
    spec["parameters"]["delta_m"] = [[0.]]
    with pytest.raises(ValueError, match="not both"):
        worker.execute_texture_analysis_job(spec)


def test_reference_baseline_from_distinct_single_frame_is_used():
    stream, result, _ = field_fixture()
    reference = np.zeros((8, 8, 3))
    reference[..., 1] = 1.
    ref = open_texture_frames_from_array(reference, cell_size_m=(1e-9,1e-9,1e-9),
                                         source_label="reference", object_id="magnet")
    values, meta = measure_delta_m(stream, result, {"baseline":"reference",
        "region":{"kind":"roi", "bounds_uv_m":[0,8e-9,0,8e-9]}}, reference_stream=ref)
    np.testing.assert_allclose(values[:,0,1], -1.)
    assert meta["baseline_source_id"] == ref.source.source_id
    assert meta["baseline_source_id"] != meta["source_id"]


def test_fem_roi_uses_p1_area_weights():
    from fullmag.analysis.textures.models import TextureFrameV1, TextureSupportV1
    from fullmag.analysis.textures.sources import TextureFrameStream

    stream0, result0, _ = field_fixture()
    a = 8e-9
    support = TextureSupportV1(support_id="fem", object_id="magnet", discretization="fem_p1",
        slice_mode="fem_exact_plane", grid_shape_uv=None, cell_size_uv_m=None,
        vertices_uv_m=np.array([[0,0],[a,0],[a,a],[0,a]]),
        triangles=np.array([[0,1,2],[0,2,3]]))
    initial = np.tile([0.,0.,1.], (4,1))
    changed = np.array([[1.,0.,0.],[0.,1.,0.],[-1.,0.,0.],[0.,-1.,0.]])
    fields = [initial, changed]
    frames = [TextureFrameV1.build(sequence=i, magnetization=m, support=support,
              source_id=stream0.source.source_id, source_time_s=i*1e-12) for i,m in enumerate(fields)]
    stream = TextureFrameStream(stream0.source, support, 2, lambda: iter(frames))
    result = replace(result0, support=support, frame_summaries=tuple(
        replace(f, frame_id=raw.frame_id) for f,raw in zip(result0.frame_summaries, frames)))
    values, meta = measure_delta_m(stream, result, {"baseline":"first_frame",
        "region":{"kind":"roi", "bounds_uv_m":[0,a,0,a]}})
    expected = (2*changed[0] + changed[1] + 2*changed[2] + changed[3])/6 - initial[0]
    np.testing.assert_allclose(values[1,0], expected)
    assert meta["quadrature"] == "fem_p1_lumped_area"
