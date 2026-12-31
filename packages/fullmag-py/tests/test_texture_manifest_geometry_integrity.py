"""Persisted metadata and geometry must be verified before analysis is reused."""
import numpy as np
import pytest
import zarr

from fullmag.analysis.textures import load_texture_result, open_texture_frames_from_array, track_textures


def _write_result(tmp_path):
    n = 48
    y, x = np.indices((n, n), dtype=float)
    x, y = x - 24, y - 24
    r = np.hypot(x, y)
    theta = np.pi * np.clip(1 - r / 13, 0, 1)
    phi = np.arctan2(y, x)
    m = np.stack((np.sin(theta) * np.cos(phi), np.sin(theta) * np.sin(phi), np.cos(theta)), axis=-1)
    stream = open_texture_frames_from_array(np.stack([m, m]), cell_size_m=(1e-9, 1e-9),
                                           times_s=[0.0, 1e-12], source_label="integrity")
    path = tmp_path / "result.textures.zarr"
    track_textures(stream, output_path=path)
    return path


@pytest.mark.parametrize("field", ["complete", "coverage", "provenance", "gaps", "mask", "contour", "extended"])
def test_modified_texture_manifest_or_geometry_is_rejected(tmp_path, field):
    path = _write_result(tmp_path)
    assert load_texture_result(path).complete
    root = zarr.open_group(str(path), mode="a")
    if field == "complete":
        root.attrs["complete"] = False
    elif field == "coverage":
        root.attrs["coverage"] = {**root.attrs["coverage"], "track_count": 999}
    elif field == "provenance":
        root.attrs["provenance"] = {**root.attrs["provenance"], "requested_execution": "altered"}
    elif field == "gaps":
        root.attrs["gaps"] = [{"reason": "altered"}]
    elif field == "extended":
        del root.attrs["manifest_extended_sha256"]
    elif field == "mask":
        # Adding a mask to a previously unmasked grid also changes its support.
        root["topology"].create_dataset("active_mask", data=np.zeros((48, 48), dtype=np.uint8))
    else:
        pts = root["detections/contour_points"]
        assert pts.shape[0] > 0
        pts[0, 0] = pts[0, 0] + 1e-9
    with pytest.raises(ValueError, match="[Mm]anifest hash mismatch|[Tt]opology hash mismatch|[Cc]ontour hash mismatch|Missing extended manifest hash"):
        load_texture_result(path)
