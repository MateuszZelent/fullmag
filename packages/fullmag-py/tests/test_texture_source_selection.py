"""Regression tests for exact stage selection and persisted result integrity."""
import json

import h5py
import numpy as np
import pytest
import zarr

from fullmag.analysis.textures import open_texture_source, open_textures, track_textures


def _field():
    field = np.zeros((2, 1, 8, 8, 3))
    field[..., 2] = 1
    return field


def _attrs():
    return {"Nx": 8, "Ny": 8, "Nz": 1, "dx": 2e-9, "dy": 2e-9, "dz": 2e-9}


def test_native_stage_names_and_conflicting_selection(tmp_path):
    path = tmp_path / "main.zarr"
    root = zarr.open_group(str(path), mode="w")
    root.attrs.update(_attrs())
    for name in ("stage_0000_relax", "stage_0001_drive"):
        root.create_dataset(f"stages/{name}/fields/m", data=_field())
        folder = path / "stages" / name
        (folder / "manifest.json").write_text(json.dumps({"stage_id": name.split("_", 2)[2], "complete": True}))
    stream = open_texture_source(path, stage_id="drive")
    assert stream.source.dataset_id == "stages/stage_0001_drive/fields/m"
    explicit = open_texture_source(path, dataset="stages/stage_0001_drive/fields/m")
    assert explicit.source.stage_id == stream.source.stage_id == "drive"
    with pytest.raises(ValueError, match="does not belong"):
        open_texture_source(path, stage_id="drive", dataset="stages/stage_0000_relax/fields/m")
    with pytest.raises(ValueError, match="Multiple stages"):
        open_texture_source(path)
    root.create_dataset("stages/stage_0002_drive/fields/m", data=_field())
    with pytest.raises(ValueError, match="ambiguous"):
        open_texture_source(path, stage_id="drive")


def test_hdf_stage_selection_is_exact(tmp_path):
    path = tmp_path / "state.h5"
    with h5py.File(path, "w") as f:
        f.attrs.update(_attrs())
        f.create_dataset("stages/stage_0000_drive/fields/m", data=_field())
        f.create_dataset("stages/stage_0001_drive_extra/fields/m", data=_field())
    stream = open_texture_source(path, stage_id="drive")
    assert stream.source.dataset_id == "stages/stage_0000_drive/fields/m"
    assert open_texture_source(path, dataset=stream.source.dataset_id).source.stage_id == "drive"
    with pytest.raises(ValueError, match="missing"):
        open_texture_source(path, stage_id="driv")


def test_persisted_result_selection_and_integrity_are_not_silenced(tmp_path):
    source = open_texture_source(_field(), cell_size_m=(2e-9, 2e-9, 2e-9),
                                 times_s=[0.0, 1e-12], stage_id="drive")
    path = tmp_path / "out.textures.zarr"
    track_textures(source, output_path=path)
    assert open_textures(path, stage_id="drive").source.stage_id == "drive"
    with pytest.raises(ValueError, match="Result stage"):
        open_textures(path, stage_id="other")
    with pytest.raises(ValueError, match="Result dataset"):
        open_textures(path, dataset_id="wrong")
    root = zarr.open_group(str(path), mode="a")
    hashes = dict(root.attrs["data_hashes"])
    hashes["tracks_sha256"] = "0" * 64
    root.attrs["data_hashes"] = hashes
    with pytest.raises(ValueError, match="Manifest hash mismatch"):
        open_textures(path)


def test_legacy_physical_time_alias_requires_explicit_seconds():
    from fullmag.analysis.textures.sources import import_skyrmion_v1_report

    rows = [{"time_s": 0.0, "x_m": 1e-9, "y_m": 2e-9, "q": -1, "status": "ok"},
            {"time_s": 1e-12, "x_m": 2e-9, "y_m": 2e-9, "q": -1, "status": "ok"}]
    payload = {"schema": "fullmag.skyrmion.v1", "source": "legacy", "layer": 0,
               "time_kind": "physical_time_s", "samples": rows}
    assert [f.time_kind for f in import_skyrmion_v1_report(payload).frame_summaries] == ["physical_s"] * 2
    inline = {"schema_version": "fullmag.skyrmion.v1", "time_kind": "physical_time_s", "samples": rows}
    assert [f.time_kind for f in open_textures(inline).frame_summaries] == ["physical_s"] * 2
    bad = [{"t_s": 0.0, "x_m": 1e-9, "y_m": 2e-9}]
    with pytest.raises(ValueError, match="explicit time_s"):
        open_textures({**inline, "samples": bad})
    with pytest.raises(ValueError, match="explicit time_s"):
        import_skyrmion_v1_report({**payload, "samples": bad})


def test_managed_root_resolves_only_one_exact_run_and_stage(tmp_path):
    path = tmp_path / "model.zarr"
    root = zarr.open_group(str(path), mode="w")
    root.attrs.update(_attrs())

    def stage(run, name):
        key = f"{run}/{name}-attempt-1/main.zarr/stages/stage_0000_{name}"
        root.create_dataset(key + "/fields/m", data=_field())
        (path / key / "manifest.json").write_text(json.dumps({"stage_id": name, "complete": True}))
        return key + "/fields/m"

    key = stage("run-live-abc", "drive")
    stream = open_texture_source(path, stage_id="drive")
    assert stream.source.dataset_id == key
    assert stream.source.run_id == "run-live-abc"
    assert open_texture_source(path).source.stage_id == "drive"
    stage("run-live-abc", "settle")
    with pytest.raises(ValueError, match="ambiguous managed stage"):
        open_texture_source(path)
    with pytest.raises(ValueError, match="ambiguous managed stage"):
        open_texture_source(path, stage_id="settle", dataset=key)
    assert open_texture_source(path, stage_id="drive").source.dataset_id == key
    stage("run-live-def", "drive")
    with pytest.raises(ValueError, match="ambiguous managed run"):
        open_texture_source(path, stage_id="drive")
    assert open_texture_source(path, dataset=key).source.run_id == "run-live-abc"
    (path / key).parents[1].joinpath("manifest.json").write_text(
        json.dumps({"stage_id": "drive", "complete": False}))
    with pytest.raises(ValueError, match="Incomplete managed stage"):
        open_texture_source(path, dataset=key)
