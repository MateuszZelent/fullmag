"""Compare partial FDM preview against the full detector and reject unsupported data."""
from dataclasses import replace
from pathlib import Path
import sys

import numpy as np
import pytest
from scipy.spatial import cKDTree

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures.magnetic_textures.generate import make_multi_skyrmion_plane
from fullmag.analysis.textures import TextureConfigV1, open_texture_source
from fullmag.analysis.textures.detectors import detect_textures
from fullmag.analysis.textures.preview import PreviewUnavailable, detect_textures_preview


@pytest.mark.parametrize("sign", (-1, 1))
def test_preview_matches_full_charge_and_center(sign):
    centers = [(24.3e-9, 39.1e-9), (72.2e-9, 40.7e-9)]
    m = sign * make_multi_skyrmion_plane(centers, nu=96, nv=80, du=1e-9, dv=1e-9,
                                        radius_m=9e-9, wall_width_m=3e-9)
    frame = next(iter(open_texture_source(m, cell_size_m=(1e-9, 1e-9, 1e-9))))
    cfg = TextureConfigV1(texture_family="skyrmion")
    full = detect_textures(frame, config=cfg)
    fast = detect_textures_preview(frame, config=cfg)
    assert len(full.detections) == len(fast.detections) == 2
    assert fast.q_total == pytest.approx(full.q_total, abs=1e-10)
    dist, idx = cKDTree([d.center_m for d in full.detections]).query([d.center_m for d in fast.detections])
    assert np.max(dist) < 0.1e-9
    for d, j in zip(fast.detections, idx):
        assert d.q_local == pytest.approx(full.detections[j].q_local, abs=0.01)
        assert d.radius_m is None and d.winding is None and d.helicity_rad is None
        assert d.quality == "insufficient_reference"


def test_preview_fails_closed_for_periodic_or_vortex():
    m = np.zeros((16, 16, 3))
    m[..., 2] = 1
    frame = next(iter(open_texture_source(m, cell_size_m=(1e-9, 1e-9, 1e-9))))
    cfg = TextureConfigV1(texture_family="skyrmion")
    periodic = replace(frame, support=replace(frame.support, periodic_axes=(True, False)))
    with pytest.raises(PreviewUnavailable):
        detect_textures_preview(periodic, config=cfg)
    with pytest.raises(PreviewUnavailable):
        detect_textures_preview(frame, config=TextureConfigV1(texture_family="vortex"))
    m[2, 2] = [0, 0, 0]
    with pytest.raises(PreviewUnavailable):
        detect_textures_preview(replace(frame, magnetization=m), config=cfg)


def test_uniform_preview_has_no_detections():
    m = np.zeros((16, 16, 3))
    m[..., 2] = 1
    frame = next(iter(open_texture_source(m, cell_size_m=(1e-9, 1e-9, 1e-9))))
    result = detect_textures_preview(frame, config=TextureConfigV1(texture_family="skyrmion"))
    assert result.scene_class == "uniform"
    assert result.detections == ()
    assert result.q_total == 0
