"""Reopened Zarr and HDF5 streams must match the source bound at open."""
import h5py
import numpy as np
import pytest
import zarr

from fullmag.analysis.textures import open_texture_source, track_textures


@pytest.mark.parametrize("kind", ["zarr", "hdf5"])
def test_reopened_source_rejects_changed_field(tmp_path, kind):
    data = np.zeros((2, 1, 8, 8, 3))
    data[..., 2] = 1
    attrs = {"Nx": 8, "Ny": 8, "Nz": 1, "dx": 2e-9, "dy": 2e-9,
             "dz": 2e-9, "times_s": [0.0, 1e-12], "stage_id": "drive"}
    path = tmp_path / ("source.zarr" if kind == "zarr" else "source.h5")
    if kind == "zarr":
        root = zarr.open_group(str(path), mode="w")
        root.attrs.update(attrs)
        root.create_dataset("m", data=data)
    else:
        with h5py.File(path, "w") as root:
            root.attrs.update(attrs)
            root.create_dataset("m", data=data)
    stream = open_texture_source(path, dataset="m", stage_id="drive")
    if kind == "zarr":
        zarr.open_group(str(path), mode="a")["m"][1, 0, 0, 0, 2] = -1
    else:
        with h5py.File(path, "r+") as root:
            root["m"][1, 0, 0, 0, 2] = -1
    output = tmp_path / "result.textures.zarr"
    with pytest.raises(ValueError, match="source changed while reading"):
        track_textures(stream, output_path=output)
    assert not output.exists()
