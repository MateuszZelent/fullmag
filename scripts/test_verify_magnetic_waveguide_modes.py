"""Offline regression tests for the W4 API verifier. No API or solver is used."""
import hashlib
from pathlib import Path
import struct
import sys
from types import SimpleNamespace

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).parent / "analysis"))
import verify_magnetic_waveguide_modes as v


def encoded(values):
    values = np.asarray(values, dtype="<f8")
    payload = values.tobytes()
    data = (b"FMTB.v1\0" + struct.pack("<II", 1, values.ndim)
            + struct.pack("<" + "Q" * values.ndim, *values.shape)
            + hashlib.sha256(payload).digest() + payload)
    digest = hashlib.sha256(data).hexdigest()
    desc = {"block_id": "test", "codec": "FMTB.v1", "dtype": "float64_le", "shape": list(values.shape),
            "units": "1", "byte_length": len(data), "sha256": digest}
    headers = {"x-fullmag-codec": "FMTB.v1", "x-fullmag-dtype": "float64_le",
               "x-fullmag-shape": ",".join(map(str, values.shape)), "x-fullmag-units": "1",
               "x-fullmag-sha256": digest}
    return data, headers, desc


def test_fmtb_checks_full_and_payload_digests_and_shape():
    data, headers, desc = encoded([[1., 2.], [3., 4.]])
    np.testing.assert_array_equal(v.decode_block(data, headers, desc, "test", "1"), [[1, 2], [3, 4]])
    with pytest.raises(ValueError):
        v.decode_block(data[:-1] + bytes([data[-1] ^ 1]), headers, desc, "test", "1")
    corrupt = bytearray(data)
    corrupt[32] ^= 1
    corrupt = bytes(corrupt)
    digest = hashlib.sha256(corrupt).hexdigest()
    with pytest.raises(ValueError, match="payload digest"):
        v.decode_block(corrupt, {**headers, "x-fullmag-sha256": digest},
                       {**desc, "sha256": digest}, "test", "1")
    with pytest.raises(ValueError):
        v.decode_block(data, headers, {**desc, "shape": [4]}, "test", "1")


def test_track_selection_requires_continuous_identity_and_times():
    times = np.arange(3) * v.DT_S
    tracks = [{"track_id": "a", "object_id": "waveguide"}]
    samples = [{"track_id": "a", "segment_id": "s", "sequence": i, "frame_id": f"f{i}",
                "detection_id": f"d{i}", "source_time_s": t, "q_local": -1.,
                "wrapped_m": [0., 0.], "unwrapped_m": [0., 0.]} for i, t in enumerate(times)]
    assert v.select_track(tracks, samples, times)[:2] == ("a", "s")
    with pytest.raises(ValueError, match="complete"):
        v.select_track(tracks, samples[:-1], times)
    with pytest.raises(ValueError, match="Repeated"):
        v.select_track(tracks, [*samples[:2], {**samples[2], "frame_id": "f0"}], times)
    with pytest.raises(ValueError, match="Unqualified"):
        v.select_track(tracks, [*samples[:2], {**samples[2], "source_time_s": 1.}], times)


class SyntheticStream:
    def __init__(self):
        mask = np.ones((40, 200), dtype=bool)
        mask[:2, :3] = False
        self.support = SimpleNamespace(plane="xy", orientation_sign=1, discretization="fdm",
                                       grid_shape_uv=(200, 40), cell_size_uv_m=(4e-9, 4e-9),
                                       origin_m=(-400e-9, -80e-9, -1e-9), active_mask=mask,
                                       roi_bounds_uv_m=None)
        self.frame_count = 64
        self.source = SimpleNamespace(source_id="synthetic")
        self.support.object_id = "waveguide"

    def __iter__(self):
        x = np.arange(200)[None, :]
        for i in range(self.frame_count):
            phase = 2*np.pi*v.FREQUENCY_HZ*i*v.DT_S
            mx = np.broadcast_to(.01*np.cos(phase) + .02*np.sin(phase) + .00001*x, (40, 200))
            field = np.stack((mx, np.zeros_like(mx), np.sqrt(1-mx*mx)), axis=-1)
            yield SimpleNamespace(sequence=i, source_time_s=i*v.DT_S, time_kind="physical_s",
                                  quality="ok", units="unit_direction", magnetization=field,
                                  source_id="synthetic", space_fingerprint="synthetic")


def test_independent_map_matches_worker_and_fit_phase():
    from fullmag.analysis.textures.transport import StraightWaveguide
    from fullmag.analysis.textures.waveguide_map import measure_waveguide_map

    stream = SyntheticStream()
    times = np.arange(stream.frame_count) * v.DT_S
    positions = np.linspace(*v.MAP["s_range_m"], v.MAP["s_samples"])
    measured, valid, reference, mask, field, rms, explained = v.independent_fields(stream, times, positions)
    np.testing.assert_allclose(field[..., 0][mask], .01 - .02j, atol=1e-13)
    assert rms > 0 and explained > .999
    guide = StraightWaveguide(tuple(v.GUIDE["origin_m"]), tuple(v.GUIDE["direction"]),
                             v.GUIDE["length_m"], v.GUIDE["width_m"])
    opts = {**v.MAP, "sample_count": len(times), "window_samples": 32, "hop_samples": 16}
    _, blocks = measure_waveguide_map(stream, guide, opts)
    valid &= valid[0].copy()[None, :]
    measured -= measured[0].copy()[None, :]
    measured[~valid] = 0.
    np.testing.assert_allclose(measured, blocks["waveguide_map_values"][1], atol=1e-14)
    np.testing.assert_array_equal(valid, blocks["waveguide_map_valid"][1])
    freq, power, spec_valid, windows = v.map_spectra(times, measured, valid, 32, 16)
    np.testing.assert_allclose(freq, blocks["waveguide_map_frequencies"][1], rtol=1e-12)
    np.testing.assert_allclose(power, blocks["waveguide_map_spectra"][1], atol=1e-18)
    np.testing.assert_array_equal(spec_valid, blocks["waveguide_map_spectra_valid"][1])
    assert len(windows) == 3


def test_reject_nonuniform_clock_and_unknown_mask():
    with pytest.raises(ValueError, match="clock"):
        v.map_spectra(np.array([0., 1., 3., 4.]), np.ones((4, 2)), np.ones((4, 2), bool), 4, 2)
    stream = SyntheticStream()
    stream.support.active_mask = np.ones((3, 4), dtype=bool)
    with pytest.raises(ValueError, match="mask"):
        v.sample_geometry(stream.support, np.array([200e-9]), 8)


def test_activation_rejects_foreign_model(tmp_path):
    root, activations = tmp_path / "w4.zarr", tmp_path / "activations"
    root.mkdir()
    activations.mkdir()
    (tmp_path / "w4.py").write_text("CASE = 'W5'\n")
    import json
    (activations / "w4.json").write_text(json.dumps({
        "schema": "fullmag.docker-dev-run-script.v1", "status": "completed", "outcome": "completed",
        "state": "terminal", "exit_code": 0, "source_sha256": "a"*64, "run_id": "run-live-" + "b"*64,
        "attempt": "c"*32, "request_id": "request", "session_id": "session"}))
    with pytest.raises(ValueError, match="model differs"):
        v.resolve_source(root, activations)


def test_mask_rejects_entire_section_when_stencil_crosses_hole():
    stream = SyntheticStream()
    pos = np.linspace(*v.MAP["s_range_m"], v.MAP["s_samples"])
    _, valid, _ = v.sample_geometry(stream.support, pos, 8)
    assert valid.all()
    # Remove an entire transverse row intersecting one of the sample stencils.
    stream.support.active_mask[2, :] = False
    _, valid, _ = v.sample_geometry(stream.support, pos, 8)
    assert not valid.any()
