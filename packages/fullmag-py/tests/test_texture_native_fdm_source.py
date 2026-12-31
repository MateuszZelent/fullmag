"""Ownership and periodicity contracts for solver-native FDM texture sources."""

from __future__ import annotations

import hashlib
import json

import h5py
import numpy as np
import pytest
import zarr

from fullmag.analysis.textures.sources import (
    open_texture_frames_from_hdf5,
    open_texture_frames_from_zarr,
)


def packed(mask):
    data = np.packbits(np.asarray(mask, dtype=bool), bitorder="little").tobytes()
    return {"encoding": "lsb0_hex_v1", "cell_count": len(mask),
            "bytes_hex": data.hex(), "sha256": hashlib.sha256(data).hexdigest()}


def layout():
    # The region legend is deliberately sparse. Region 0 can still be magnetic.
    return {"backend": "fdm", "grid_cells": [4, 3, 1],
            "cell_size": [2e-9, 3e-9, 1e-9], "origin_m": [0., 0., 0.],
            "periodic_axes": [True, False, False], "magnetic_object_id": "film",
            "object_ids": ["conductor", "film"],
            "active_mask_lsb0": packed([True] * 10 + [False] * 2),
            "region_mask_runs": [[1, 2, 1]],
            "region_legend": [{"region_id": "edge", "object_id": "film"}],
            "grid_fingerprint": "native-grid"}


def write_store(tmp_path, native_layout, kind="zarr"):
    # Native stage-autosave rows are component-major, x-fastest.
    count = 12 if native_layout["backend"] == "fdm" else 18
    m = np.zeros((2, 3, count), dtype=np.float64)
    m[0, 0] = np.arange(count) + 1
    m[1, 1] = np.arange(count) + 1
    rows = m.reshape(2, -1)
    attrs = {"dimension_order": ["sample", "value"], "storage_layout": "soa_component_major",
             "component_count": 3, "component_order": "xyz", "quantity": "m",
             "time_s": [0., 1e-12], "provenance": {"layout": native_layout}}
    if kind == "hdf5":
        path = tmp_path / "run.h5"
        with h5py.File(path, "w") as store:
            ds = store.create_dataset("stages/drive/fields/m", data=rows)
            for key, value in attrs.items():
                ds.attrs[key] = json.dumps(value) if isinstance(value, (dict, list)) else value
        return path, open_texture_frames_from_hdf5
    path = tmp_path / "run.zarr"
    store = zarr.open_group(str(path), mode="w")
    ds = store.create_dataset("stages/drive/fields/m", data=rows)
    ds.attrs.update(attrs)
    return path, open_texture_frames_from_zarr


@pytest.mark.parametrize("kind", ["zarr", "hdf5"])
def test_native_owner_mask_and_periodicity_are_not_region_membership(tmp_path, kind):
    path, open_source = write_store(tmp_path, layout(), kind)
    stream = open_source(path, stage_id="drive")
    assert stream.support.object_id == "film"
    assert stream.support.periodic_axes == (True, False)
    np.testing.assert_array_equal(stream.support.active_mask.ravel(), [True] * 10 + [False] * 2)
    assert stream.source.manifest_meta["fdm_support"]["ownership"] == "source"
    assert stream.source.manifest_meta["fdm_support"]["region_mask_sha256"]
    frames = list(stream)
    assert len(frames) == 2
    assert frames[0].magnetization[0, 0, 0] == 1
    with pytest.raises(ValueError, match="object_mismatch"):
        open_source(path, stage_id="drive", object_id="conductor")
    with pytest.raises(ValueError, match="support_mismatch"):
        open_source(path, stage_id="drive", periodic_axes=(False, False))
    with pytest.raises(ValueError, match="support_mismatch"):
        open_source(path, stage_id="drive", active_mask=np.ones((1, 3, 4), dtype=bool))


def test_corrupt_packed_mask_is_rejected(tmp_path):
    native = layout()
    native["active_mask_lsb0"]["sha256"] = "0" * 64
    path, open_source = write_store(tmp_path, native)
    with pytest.raises(ValueError, match="mask digest mismatch"):
        open_source(path, stage_id="drive")


def test_legacy_object_ids_do_not_establish_magnetic_ownership(tmp_path):
    native = layout()
    del native["magnetic_object_id"]
    native["object_ids"] = ["conductor"]
    path, open_source = write_store(tmp_path, native)
    with pytest.raises(ValueError, match="ambiguous_object"):
        open_source(path, stage_id="drive")
    with pytest.raises(ValueError, match="ambiguous_object"):
        open_source(path, stage_id="drive", object_id="film")
    stream = open_source(path, stage_id="drive", object_id="film",
                         active_mask=np.array([True] * 10 + [False] * 2))
    assert stream.source.manifest_meta["fdm_support"]["ownership"] == "operator_declared"


def test_multilayer_selects_native_grid_offset_and_mask(tmp_path):
    native = {"backend": "fdm_multilayer", "periodic_axes": [False, True, False],
              "layers": [
                  {"object_id": "bottom", "native_grid": [2, 3, 1],
                   "native_cell_size": [2e-9, 3e-9, 1e-9], "native_origin": [0., 0., 0.],
                   "native_active_mask_lsb0": None, "value_offset": 0, "value_count": 6},
                  {"object_id": "top", "native_grid": [4, 3, 1],
                   "native_cell_size": [4e-9, 6e-9, 1e-9], "native_origin": [0., 0., 8e-9],
                   "native_active_mask_lsb0": packed([True] * 11 + [False]),
                   "native_grid_fingerprint": "top-grid", "value_offset": 6, "value_count": 12},
              ]}
    path, open_source = write_store(tmp_path, native)
    with pytest.raises(ValueError, match="ambiguous_object"):
        open_source(path, stage_id="drive")
    stream = open_source(path, stage_id="drive", object_id="top")
    assert stream.support.object_id == "top"
    assert stream.support.periodic_axes == (False, True)
    assert stream.source.manifest_meta["fdm_support"]["grid_fingerprint"] == "top-grid"
    assert list(stream)[0].magnetization[0, 0, 0] == 7
    assert not stream.support.active_mask.ravel()[-1]


@pytest.mark.parametrize("operation", ["detect", "track"])
def test_worker_exposes_native_support_evidence(tmp_path, operation):
    from fullmag.analysis.textures.worker import execute_texture_analysis_job

    path, _ = write_store(tmp_path, layout())
    result = execute_texture_analysis_job({"operation": operation, "source_path": str(path),
                                           "stage_id": "drive", "support": {"plane": "xy"}})
    evidence = result["summary"]["fdm_support"]
    assert evidence["object_id"] == "film"
    assert evidence["ownership"] == "source"
    assert evidence["periodic_axes"] == [True, False, False]
    assert evidence["active_mask_sha256"]


@pytest.mark.parametrize("kind", ["zarr", "hdf5"])
def test_flipped_plane_reorders_native_periodicity_and_mask(tmp_path, kind):
    path, open_source = write_store(tmp_path, layout(), kind)
    stream = open_source(path, stage_id="drive", orientation_sign=-1, periodic_axes=(False, True))
    assert stream.support.periodic_axes == (False, True)
    assert stream.support.grid_shape_uv == (3, 4)
    np.testing.assert_array_equal(stream.support.active_mask,
                                  np.asarray([True] * 10 + [False] * 2).reshape(3, 4).T)
    assert list(stream)[0].magnetization.shape == (4, 3, 3)
    with pytest.raises(ValueError, match="support_mismatch"):
        open_source(path, stage_id="drive", orientation_sign=-1, periodic_axes=(True, False))


def test_stage_cannot_borrow_root_layout_from_another_stage(tmp_path):
    path, open_source = write_store(tmp_path, layout())
    store = zarr.open_group(str(path), mode="a")
    store.attrs["provenance"] = {"layout": layout()}
    field = store["stages/drive/fields/m"]
    del field.attrs["provenance"]
    with pytest.raises(ValueError, match="missing_support"):
        open_source(path, stage_id="drive")


def test_stage_layout_wins_over_last_stage_root_layout(tmp_path):
    path, open_source = write_store(tmp_path, layout())
    store = zarr.open_group(str(path), mode="a")
    other = layout()
    other["magnetic_object_id"] = "previous"
    other["periodic_axes"] = [False, True, False]
    store.attrs["provenance"] = {"layout": other}
    stream = open_source(path, stage_id="drive")
    assert stream.support.object_id == "film"
    assert stream.support.periodic_axes == (True, False)


def test_waveguide_uses_selected_native_layer_and_rejects_inactive_sections(tmp_path):
    from fullmag.analysis.textures.transport import StraightWaveguide
    from fullmag.analysis.textures.waveguide_sources import read_waveguide_sections

    native = {"backend": "fdm_multilayer", "periodic_axes": [False, False, False],
              "layers": [
                  {"object_id": "bottom", "native_grid": [2, 3, 1],
                   "native_cell_size": [2e-9, 3e-9, 1e-9], "native_origin": [0., 0., 0.],
                   "native_active_mask_lsb0": None, "value_offset": 0, "value_count": 6},
                  {"object_id": "top", "native_grid": [4, 3, 1],
                   "native_cell_size": [2e-9, 3e-9, 1e-9], "native_origin": [0., 0., 8e-9],
                   "native_active_mask_lsb0": None, "value_offset": 6, "value_count": 12},
              ]}
    rows = []
    for i in range(3):
        m = np.zeros((18, 3))
        m[:6, 0], m[:6, 2] = 0.8, 0.6
        m[6:, 0], m[6:, 2] = 0.1 * i, 1.
        rows.append(m.T.ravel())
    path = tmp_path / "multilayer.zarr"
    root = zarr.open_group(str(path), mode="w")
    ds = root.create_dataset("stages/drive/fields/m", data=np.asarray(rows))
    ds.attrs.update({"dimension_order": ["sample", "value"], "storage_layout": "soa_component_major",
                     "component_count": 3, "component_order": "xyz", "quantity": "m",
                     "time_s": [0., 1e-12, 2e-12], "provenance": {"layout": native}})
    guide = StraightWaveguide(origin_m=(0., 4.5e-9), direction=(1., 0.), length_m=8e-9, width_m=2e-9)
    settings = {"left_s_m": [2e-9], "right_s_m": [5e-9], "transverse_samples": 3,
                "equilibrium_frame_index": 0, "full_grid_is_waveguide": True, "component": "x"}
    stream = open_texture_frames_from_zarr(path, stage_id="drive", object_id="top")
    result = read_waveguide_sections(stream.source, stream.support, guide, settings)
    assert result["geometry"]["grid_shape"] == [4, 3, 1]
    assert result["geometry"]["object_id"] == "top"
    assert np.abs(result["left_branch_signals"][2]).max() > 0

    native["layers"][1]["native_active_mask_lsb0"] = packed(
        [i != 5 for i in range(12)])
    ds.attrs["provenance"] = {"layout": native}
    stream = open_texture_frames_from_zarr(path, stage_id="drive", object_id="top")
    with pytest.raises(ValueError, match="inactive or unowned"):
        read_waveguide_sections(stream.source, stream.support, guide, settings)
