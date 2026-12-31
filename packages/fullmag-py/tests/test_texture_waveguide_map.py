"""Regression tests for bounded measured waveguide maps."""
import hashlib
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import pytest

from fullmag.analysis.textures.transport import StraightWaveguide
from fullmag.analysis.textures.waveguide_map import measure_waveguide_map, write_waveguide_map


class Stream:
    def __init__(self, *, missing=(), irregular=False, mask=None):
        self.support = SimpleNamespace(
            discretization="fdm", plane="xy", orientation_sign=1,
            grid_shape_uv=(16, 8), cell_size_uv_m=(1e-9, 1e-9),
            origin_m=(0., 0., 0.), active_mask=mask, roi_bounds_uv_m=None,
            object_id="guide")
        self.source = SimpleNamespace(source_id="source")
        self.frame_count = 16
        self.missing = missing
        self.irregular = irregular

    def __iter__(self):
        for i in range(self.frame_count):
            field = np.zeros((8, 16, 3))
            field[..., 0] = 0.3 + np.sin(2 * np.pi * 2 * i / 8)
            yield SimpleNamespace(
                magnetization=None if i in self.missing else field, units="unit_direction",
                time_kind="physical_s", source_time_s=(i + (0.25 if self.irregular and i == 5 else 0)) * 1e-12,
                source_id="source", space_fingerprint="geometry")


GUIDE = StraightWaveguide((0., 4e-9), (1., 0.), 16e-9, 4e-9)
OPTIONS = dict(s_range_m=[2e-9, 13e-9], s_samples=4, transverse_samples=4,
               component="x", equilibrium_frame_index=0, sample_count=16,
               window_samples=8, hop_samples=4)


def test_measured_delta_and_window_power():
    meta, blocks = measure_waveguide_map(Stream(), GUIDE, OPTIONS)
    delta = blocks[meta["map_block_id"]][1]
    power = blocks[meta["spectra_block_id"]][1]
    frequencies = blocks[meta["frequencies_block_id"]][1]
    assert delta.shape == (16, 4)
    assert power.shape == (3, 4, 5)
    assert np.allclose(delta[:, 0], np.sin(2 * np.pi * 2 * np.arange(16) / 8))
    assert np.all(np.argmax(power, axis=-1) == 2)
    assert frequencies[2] == pytest.approx(2 / (8e-12))
    w = np.hanning(8)
    expected = np.sum((delta[:8, 0] * w) ** 2) / np.dot(w, w)
    assert power[0, 0].sum() == pytest.approx(expected)
    assert meta["windows"][1] == dict(start_index=4, end_index_exclusive=12,
                                      center_time_s=pytest.approx(7.5e-12))
    assert meta["propagation_direction"] is None


def test_missing_frames_and_mask_do_not_create_spectra():
    mask = np.ones((8, 16), dtype=bool)
    mask[:, 2] = False
    meta, blocks = measure_waveguide_map(Stream(missing=(5,), mask=mask), GUIDE, OPTIONS)
    valid = blocks[meta["map_valid_block_id"]][1]
    spectral_valid = blocks[meta["spectra_valid_block_id"]][1]
    assert not valid[5].any()
    assert not spectral_valid[0].any()
    assert not spectral_valid[1].any()
    assert spectral_valid[2, 1:].all()
    assert not valid[:, 0].any()
    assert not spectral_valid[:, 0].any()


def test_reject_irregular_geometry_and_budget():
    with pytest.raises(ValueError, match="uniformly"):
        measure_waveguide_map(Stream(irregular=True), GUIDE, OPTIONS)
    stream = Stream()
    stream.support.discretization = "fem_p1"
    stream.support.periodic_axes = (False, False)
    stream.support.vertices_uv_m = None
    stream.support.triangles = None
    with pytest.raises(ValueError, match="FEM"):
        measure_waveguide_map(stream, GUIDE, OPTIONS)
    stream = Stream()
    stream.frame_count = 4096
    with pytest.raises(ValueError, match="budget"):
        measure_waveguide_map(stream, GUIDE, {**OPTIONS, "s_samples": 2048,
                                              "sample_count": 4096, "window_samples": 64})
    with pytest.raises(ValueError, match="equilibrium_frame_index"):
        measure_waveguide_map(stream, GUIDE, {**OPTIONS, "equilibrium_frame_index": -1})


def test_sidecar_is_exclusive_and_descriptors_match(tmp_path: Path):
    path = tmp_path / "blocks.bin"
    meta, descriptors = write_waveguide_map(Stream(), GUIDE, OPTIONS, path)
    raw = path.read_bytes()
    offset = 0
    for desc in descriptors:
        assert desc["offset"] == offset
        part = raw[offset:offset + desc["byte_length"]]
        assert hashlib.sha256(part).hexdigest() == desc["sha256"]
        assert np.prod(desc["shape"]) * 8 == len(part)
        assert np.isfinite(np.frombuffer(part, dtype="<f8")).all()
        offset += len(part)
    assert offset == len(raw)
    with pytest.raises(FileExistsError):
        write_waveguide_map(Stream(), GUIDE, OPTIONS, path)
    assert path.read_bytes() == raw
    assert meta["schema"] == "waveguide_map.v1"

def test_fem_cut_uses_only_existing_triangles_and_barycentric_values():
    class FemStream(Stream):
        def __init__(self):
            super().__init__()
            self.support.discretization = "fem_p1"
            self.support.periodic_axes = (False, False)
            self.support.quality = "ok"
            # The right half of the guide is absent from the mesh.
            self.support.vertices_uv_m = np.array([[0, 0], [8e-9, 0], [8e-9, 8e-9], [0, 8e-9]])
            self.support.triangles = np.array([[0, 1, 2], [0, 2, 3]])
        def __iter__(self):
            for i in range(self.frame_count):
                field = np.zeros((4, 3))
                field[:, 0] = self.support.vertices_uv_m[:, 0] / 8e-9 * np.sin(2*np.pi*2*i/8)
                yield SimpleNamespace(magnetization=field, units="unit_direction", time_kind="physical_s",
                    source_time_s=i*1e-12, source_id="source", space_fingerprint="mesh")
    meta, blocks = measure_waveguide_map(FemStream(), GUIDE, OPTIONS)
    values = blocks[meta["map_block_id"]][1]
    valid = blocks[meta["map_valid_block_id"]][1]
    assert valid[:, :2].all() and not valid[:, 2:].any()
    assert values[1, 0] == pytest.approx((2e-9 / 8e-9) * np.sin(np.pi / 2))
    assert np.all(values[:, 2:] == 0)
