"""Portable archived Zarr identity must survive relocation without accepting changes."""
from dataclasses import replace
import shutil

import numpy as np
import pytest
import zarr

from fullmag.analysis.textures import TextureConfigV1, load_texture_result, open_texture_source, track_textures


def _store(path):
    root = zarr.open_group(str(path), mode="w")
    root.attrs.update({"Nx": 8, "Ny": 8, "Nz": 1, "dx": 2e-9, "dy": 2e-9, "dz": 2e-9,
                       "times_s": [0.0, 1e-12], "stage_id": "drive"})
    field = np.zeros((2, 1, 8, 8, 3))
    field[..., 2] = 1.0
    root.create_dataset("m", data=field)


def test_portable_resume_relocates_verified_content(tmp_path):
    original, moved = tmp_path / "original.zarr", tmp_path / "renamed.zarr"
    _store(original)
    shutil.copytree(original, moved)
    opts = dict(dataset="m", stage_id="drive", object_id="film", portable_identity=True)
    a = open_texture_source(original, **opts)
    b = open_texture_source(moved, **opts)
    assert a.source.source_id == b.source.source_id
    assert a.source.content_hash == b.source.content_hash
    assert a.source.path != b.source.path
    assert [f.frame_id for f in a] == [f.frame_id for f in b]
    checkpoint = tmp_path / "checkpoint.textures.zarr"
    config = TextureConfigV1()
    with pytest.raises(RuntimeError, match="checkpoint saved"):
        track_textures(a, config=config, output_path=checkpoint, interrupt_after_frames=1)
    result = track_textures(b, config=config, output_path=checkpoint, resume=True)
    stored = load_texture_result(checkpoint)
    assert result.source.path == stored.source.path == a.source.path
    assert stored.source.manifest_meta["portable_locations"] == [a.source.path, b.source.path]


def test_portable_resume_rejects_changed_later_frame_support_and_identity(tmp_path):
    original, moved = tmp_path / "original.zarr", tmp_path / "renamed.zarr"
    _store(original)
    shutil.copytree(original, moved)
    opts = dict(dataset="m", stage_id="drive", object_id="film", portable_identity=True)
    a = open_texture_source(original, **opts)
    checkpoint = tmp_path / "checkpoint.textures.zarr"
    config = TextureConfigV1()
    with pytest.raises(RuntimeError, match="checkpoint saved"):
        track_textures(a, config=config, output_path=checkpoint, interrupt_after_frames=1)
    root = zarr.open_group(str(moved), mode="a")
    root["m"][1, 0, 0, 0, 2] = -1.0
    changed = open_texture_source(moved, **opts)
    assert changed.source.content_hash != a.source.content_hash
    with pytest.raises(ValueError, match="Source identity mismatch"):
        track_textures(changed, config=config, output_path=checkpoint, resume=True)
    different_object = open_texture_source(original, **{**opts, "object_id": "other"})
    with pytest.raises(ValueError, match="Texture support changed"):
        track_textures(different_object, config=config, output_path=checkpoint, resume=True)
    with pytest.raises(ValueError, match="configuration changed"):
        track_textures(a, config=replace(config, max_cores=3), output_path=checkpoint, resume=True)
    forged = replace(a.source, content_hash="0" * 64)
    with pytest.raises(ValueError, match="Portable source identity changed"):
        track_textures(a, source=forged, config=config, output_path=checkpoint, resume=True)


def test_default_identity_remains_path_bound(tmp_path):
    original, moved = tmp_path / "original.zarr", tmp_path / "renamed.zarr"
    _store(original)
    shutil.copytree(original, moved)
    opts = dict(dataset="m", stage_id="drive", object_id="film")
    a = open_texture_source(original, **opts)
    b = open_texture_source(moved, **opts)
    portable = open_texture_source(original, **opts, portable_identity=True)
    assert a.source.source_id != b.source.source_id
    assert a.source.source_id != portable.source.source_id
    assert "portable_identity_version" not in a.source.manifest_meta


def test_portable_stream_detects_change_after_open(tmp_path):
    path = tmp_path / "source.zarr"
    _store(path)
    stream = open_texture_source(path, dataset="m", stage_id="drive",
                                 object_id="film", portable_identity=True)
    root = zarr.open_group(str(path), mode="a")
    root["m"][1, 0, 0, 0, 2] = -1.0
    with pytest.raises(ValueError, match="changed while reading"):
        list(stream)


def test_portable_resume_rejects_mask_and_session_identity(tmp_path):
    path = tmp_path / "source.zarr"
    _store(path)
    options = dict(dataset="m", stage_id="drive", object_id="film", portable_identity=True)
    mask = np.ones((1, 8, 8), dtype=bool)
    stream = open_texture_source(path, active_mask=mask, **options)
    checkpoint = tmp_path / "checkpoint.textures.zarr"
    with pytest.raises(RuntimeError, match="checkpoint saved"):
        track_textures(stream, output_path=checkpoint, interrupt_after_frames=1)
    changed_mask = mask.copy()
    changed_mask[0, 0, 0] = False
    changed = open_texture_source(path, active_mask=changed_mask, **options)
    with pytest.raises(ValueError, match="Texture support changed"):
        track_textures(changed, output_path=checkpoint, resume=True)
    for kind in ("live_session", "saved_study"):
        forged = replace(stream.source, source_kind=kind)
        with pytest.raises(ValueError, match="requires an archived Zarr source"):
            track_textures(stream, source=forged, output_path=checkpoint, resume=True)
