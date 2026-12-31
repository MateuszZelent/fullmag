"""Checkpoint resume must prove the exact inputs already measured."""
from dataclasses import replace

import numpy as np
import pytest

from fullmag.analysis.textures import open_texture_frames_from_array, track_textures
from fullmag.analysis.textures.sources import TextureFrameStream


def _stream(count=4):
    m = np.zeros((count, 1, 6, 6, 3), dtype=np.float64)
    m[..., 2] = 1.0
    return open_texture_frames_from_array(
        m[:, 0], cell_size_m=(1e-9, 1e-9), times_s=[i * 1e-12 for i in range(count)],
        source_label="checkpoint-test", stage_id="ringdown",
    )


def _with_frames(stream, frames, source=None):
    return TextureFrameStream(source or stream.source, stream.support, len(frames), lambda: iter(frames))


def _checkpoint(stream, path):
    with pytest.raises(RuntimeError, match="interrupted after 2 frames"):
        track_textures(stream, output_path=path, interrupt_after_frames=2, chunk_size=2)


@pytest.mark.parametrize("change", ["quality", "energy", "values", "units"])
def test_texture_checkpoint_rejects_changed_prefix_inputs(tmp_path, change):
    stream = _stream()
    output = tmp_path / "partial.textures.zarr"
    _checkpoint(stream, output)
    frames = list(stream)
    original_id = frames[1].frame_id
    if change == "quality":
        frames[1] = replace(frames[1], quality="missing_frame", reason_codes=("missing_frame",))
    elif change == "energy":
        frames[1] = replace(frames[1], energy_J=2e-21)
    elif change == "values":
        values = frames[1].magnetization.copy()
        values[0, 0] = (1, 0, 0)
        frames[1] = replace(frames[1], magnetization=values)
    else:
        frames[1] = replace(frames[1], units="A/m")
    # A caller can alter an existing frame without rebuilding its ID.
    assert frames[1].frame_id == original_id
    with pytest.raises(ValueError, match="Source frame 1 changed"):
        track_textures(_with_frames(stream, frames), output_path=output, resume=True)
    from fullmag.analysis.textures import load_texture_result
    assert load_texture_result(output).complete is False


def test_texture_checkpoint_accepts_verified_append_and_rejects_identity_change(tmp_path):
    initial = _stream(3)
    output = tmp_path / "partial.textures.zarr"
    _checkpoint(initial, output)
    extended = _stream(4)
    changed_source = replace(extended.source, stage_id="another-stage")
    with pytest.raises(ValueError, match="Source identity changed"):
        track_textures(_with_frames(extended, list(extended), changed_source), output_path=output, resume=True)
    resumed = track_textures(extended, output_path=output, resume=True)
    fresh = track_textures(extended)
    assert resumed.complete and len(resumed.frame_summaries) == 4
    assert [f.to_summary_dict() for f in resumed.frame_summaries] == [f.to_summary_dict() for f in fresh.frame_summaries]
