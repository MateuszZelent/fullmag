"""Tests for unified texture sources (memory, Zarr v2/v3/ZIP, HDF5) and skyrmion.v1 adapter."""

from __future__ import annotations

import gzip
import json
from pathlib import Path
import zipfile

import h5py
import numpy as np
import pytest
import zarr

from fullmag.analysis.textures.models import (
    QUALITY_CODES,
    SKYRMION_SCHEMA_V1,
    TEXTURE_SCHEMA_V1,
    TextureConfigV1,
    deterministic_id,
    resolve_analysis_device,
)
from fullmag.analysis.textures.sources import (
    export_skyrmion_v1_report,
    import_skyrmion_v1_report,
    open_texture_frames_from_array,
    open_texture_frames_from_hdf5,
    open_texture_frames_from_zarr,
    open_texture_source,
    validate_physical_time_axis,
)

REPO_ROOT = Path(__file__).resolve().parents[3]
FIG3_5_REPORT_PATH = (
    REPO_ROOT
    / "public_docs"
    / "site"
    / "_static"
    / "tutorials"
    / "skyrmion-fege"
    / "fig3_5.skyrmion.json"
)


def _sample_tzyxc(nt: int = 3, nz: int = 2, ny: int = 6, nx: int = 8) -> np.ndarray:
    iz, iy, ix = np.meshgrid(np.arange(nz), np.arange(ny), np.arange(nx), indexing="ij")
    frames = []
    for it in range(nt):
        raw = np.stack(
            [
                np.sin(0.2 * (ix + it)),
                np.cos(0.2 * (iy - it)),
                1.5 + 0.1 * iz,
            ],
            axis=-1,
        )
        raw /= np.linalg.norm(raw, axis=-1, keepdims=True)
        frames.append(raw)
    return np.stack(frames, axis=0).astype(np.float64)


def _write_zarr_v3_directory(
    root_dir: Path,
    data_tzyxc: np.ndarray,
    times_s: list[float],
    *,
    cell_size_m: tuple[float, float, float] = (2e-9, 3e-9, 4e-9),
    use_gzip: bool = False,
) -> Path:
    root_dir.mkdir(parents=True, exist_ok=True)
    nt, nz, ny, nx, nc = data_tzyxc.shape
    dx, dy, dz = cell_size_m
    (root_dir / "zarr.json").write_text(
        json.dumps(
            {
                "zarr_format": 3,
                "node_type": "group",
                "attributes": {
                    "Nx": nx,
                    "Ny": ny,
                    "Nz": nz,
                    "dx": dx,
                    "dy": dy,
                    "dz": dz,
                    "Tx": nx * dx,
                    "Ty": ny * dy,
                    "Tz": nz * dz,
                    "PBCx": 1,
                    "PBCy": 0,
                },
            }
        ),
        encoding="utf-8",
    )
    arr_dir = root_dir / "m"
    arr_dir.mkdir(parents=True, exist_ok=True)
    codecs = [{"name": "bytes", "configuration": {"endian": "little"}}]
    if use_gzip:
        codecs.append({"name": "gzip", "configuration": {"level": 1}})
    (arr_dir / "zarr.json").write_text(
        json.dumps(
            {
                "zarr_format": 3,
                "node_type": "array",
                "shape": [nt, nz, ny, nx, nc],
                "data_type": "float64",
                "chunk_grid": {
                    "name": "regular",
                    "configuration": {"chunk_shape": [1, nz, ny, nx, nc]},
                },
                "chunk_key_encoding": {
                    "name": "default",
                    "configuration": {"separator": "/"},
                },
                "fill_value": 0.0,
                "codecs": codecs,
                "attributes": {"time_s": times_s, "quantity": "m", "component_order": "xyz"},
            }
        ),
        encoding="utf-8",
    )
    for it in range(nt):
        chunk_file = arr_dir / "c" / str(it) / "0" / "0" / "0" / "0"
        chunk_file.parent.mkdir(parents=True, exist_ok=True)
        raw_bytes = np.ascontiguousarray(data_tzyxc[it : it + 1], dtype="<f8").tobytes()
        if use_gzip:
            raw_bytes = gzip.compress(raw_bytes)
        chunk_file.write_bytes(raw_bytes)
    return root_dir


def test_models_quality_codes_deterministic_ids_and_device_policy() -> None:
    required_codes = {
        "ok",
        "under_resolved",
        "ambiguous",
        "edge_clipped",
        "missing_frame",
        "unsupported_geometry",
        "insufficient_sampling",
        "not_identifiable",
    }
    assert required_codes.issubset(set(QUALITY_CODES))

    id_a = deterministic_id("trk", "src_1", 0, (50e-9, 50e-9))
    id_b = deterministic_id("trk", "src_1", 0, (50e-9, 50e-9))
    id_c = deterministic_id("trk", "src_1", 1, (50e-9, 50e-9))
    assert id_a == id_b
    assert id_a != id_c

    assert resolve_analysis_device("auto") == ("auto", "cpu")
    assert resolve_analysis_device("cpu") == ("cpu", "cpu")
    cfg = TextureConfigV1(requested_device="auto")
    assert cfg.requested_device == "auto"
    assert cfg.resolved_device == "cpu"

    with pytest.raises(ValueError, match="Forced GPU"):
        resolve_analysis_device("gpu")
    with pytest.raises(ValueError, match="Forced GPU"):
        TextureConfigV1(requested_device="gpu")


def test_identical_data_across_memory_zarr_v2_v3_zip_and_hdf5(tmp_path: Path) -> None:
    data = _sample_tzyxc(nt=4, nz=3, ny=5, nx=7)
    times = [0.0, 1.0e-10, 2.5e-10, 4.0e-10]
    dx, dy, dz = 2.0e-9, 3.0e-9, 4.0e-9
    nt, nz, ny, nx, _ = data.shape

    # 1. In-memory
    mem_stream = open_texture_frames_from_array(
        data,
        cell_size_m=(dx, dy, dz),
        times_s=times,
        layer=2,
        periodic_axes=(True, False),
    )

    # 2. Zarr v2 directory
    z2_path = tmp_path / "run_v2.zarr"
    z2_root = zarr.open_group(str(z2_path), mode="w")
    z2_root.attrs.update(
        {
            "Nx": nx,
            "Ny": ny,
            "Nz": nz,
            "dx": dx,
            "dy": dy,
            "dz": dz,
            "Tx": nx * dx,
            "Ty": ny * dy,
            "Tz": nz * dz,
            "PBCx": 1,
            "PBCy": 0,
        }
    )
    z2_arr = z2_root.create_dataset("m", data=data, chunks=(1, nz, ny, nx, 3), dtype="<f8")
    z2_arr.attrs.update({"time_s": times, "component_order": "xyz"})
    z2_stream = open_texture_source(z2_path, layer=2)

    # 3. Zarr v2 ZIP
    z2_zip_path = tmp_path / "run_v2.zarr.zip"
    with zarr.storage.ZipStore(str(z2_zip_path), mode="w") as zstore:
        zz_root = zarr.open_group(store=zstore, mode="w")
        zz_root.attrs.update(dict(z2_root.attrs))
        zz_arr = zz_root.create_dataset("m", data=data, chunks=(1, nz, ny, nx, 3), dtype="<f8")
        zz_arr.attrs.update({"time_s": times, "component_order": "xyz"})
    z2_zip_stream = open_texture_source(z2_zip_path, layer=2)

    # 4. Zarr v3 directory (with gzip codec)
    z3_path = _write_zarr_v3_directory(
        tmp_path / "run_v3.zarr", data, times, cell_size_m=(dx, dy, dz), use_gzip=True
    )
    z3_stream = open_texture_frames_from_zarr(z3_path, layer=2)
    original = z3_stream.source
    proof = z3_stream.zarr_location_proof(str(z3_path.resolve()))
    assert proof["source_id"] == original.source_id and proof["content_hash"] == original.content_hash
    other = z3_stream.zarr_location_proof("/opt/fullmag/script-output/run_v3.zarr")
    assert other["source_id"] != original.source_id and other["content_hash"] != original.content_hash
    assert z3_stream.source == original

    # 5. Zarr v3 ZIP
    z3_zip_path = tmp_path / "run_v3.zarr.zip"
    with zipfile.ZipFile(z3_zip_path, mode="w") as zf:
        for file_path in sorted(z3_path.rglob("*")):
            if file_path.is_file():
                zf.write(file_path, file_path.relative_to(z3_path).as_posix())
    z3_zip_stream = open_texture_frames_from_zarr(z3_zip_path, layer=2)

    # 6. HDF5 stage autosave layout
    h5_path = tmp_path / "results.h5"
    with h5py.File(h5_path, "w") as h5f:
        dset = h5f.create_dataset(
            "stages/stage_0000_dyn/fields/m",
            data=data.reshape(nt, -1),
            dtype="<f8",
        )
        dset.attrs["quantity"] = "m"
        dset.attrs["storage_layout"] = "aos_interleaved"
        dset.attrs["component_count"] = 3
        dset.attrs["component_order"] = "xyz"
        dset.attrs["grid_cells"] = [nx, ny, nz]
        dset.attrs["cell_size_m"] = [dx, dy, dz]
        dset.attrs["time_s"] = times
        dset.attrs["PBCx"] = 1
        dset.attrs["PBCy"] = 0
        # The native writer records magnetic ownership separately from regions.
        dset.attrs["provenance"] = json.dumps({"layout": {
            "backend": "fdm", "grid_cells": [nx, ny, nz], "cell_size": [dx, dy, dz],
            "origin_m": [0., 0., 0.], "magnetic_object_id": "default",
            "periodic_axes": [True, False, False], "active_mask_lsb0": None,
        }})
    h5_stream = open_texture_frames_from_hdf5(h5_path, layer=2)

    streams = [mem_stream, z2_stream, z2_zip_stream, z3_stream, z3_zip_stream, h5_stream]
    ref_frames = list(mem_stream)
    assert len(ref_frames) == nt

    for stream in streams[1:]:
        frames = list(stream)
        assert len(frames) == nt
        assert stream.support.layer_index == 2
        assert stream.support.grid_shape_uv == (nx, ny)
        assert stream.support.cell_size_uv_m == pytest.approx((dx, dy))
        assert stream.support.slice_coordinate_m == pytest.approx(2.5 * dz)
        assert stream.support.periodic_axes == (True, False)
        for ref_f, cur_f in zip(ref_frames, frames):
            assert cur_f.source_time_s == pytest.approx(ref_f.source_time_s)
            assert cur_f.time_kind == "physical_s"
            assert cur_f.sample_hash == ref_f.sample_hash
            np.testing.assert_allclose(cur_f.magnetization, ref_f.magnetization, rtol=0.0, atol=1e-15)


def test_missing_time_allows_statics_while_assumed_1ps_is_rejected_for_velocity_and_hz(
    tmp_path: Path,
) -> None:
    single_plane = _sample_tzyxc(nt=1, nz=1, ny=4, nx=5)[0, 0]
    static_stream = open_texture_frames_from_array(single_plane, cell_size_m=(2e-9, 2e-9))
    static_frames = list(static_stream)
    assert len(static_frames) == 1
    assert static_frames[0].time_kind == "static"
    assert static_frames[0].source_time_s is None

    with pytest.raises(ValueError, match="non-transport time_kind='static'"):
        validate_physical_time_axis(static_frames, purpose="physical velocity")

    # Archive with synthetic assumed_1ps clock
    data = _sample_tzyxc(nt=5, nz=1, ny=4, nx=5)
    z_path = tmp_path / "assumed.zarr"
    root = zarr.open_group(str(z_path), mode="w")
    root.attrs.update({"Nx": 5, "Ny": 4, "Nz": 1, "dx": 2e-9, "dy": 2e-9, "dz": 2e-9})
    arr = root.create_dataset("m", data=data, dtype="<f8")
    arr.attrs.update(
        {
            "time_s": [i * 1.0e-12 for i in range(5)],
            "time_kind": "assumed_1ps",
        }
    )
    assumed_frames = list(open_texture_source(z_path))
    assert all(f.time_kind == "assumed_1ps" for f in assumed_frames)

    with pytest.raises(ValueError, match="assumed_1ps"):
        validate_physical_time_axis(assumed_frames, purpose="physical velocity")
    with pytest.raises(ValueError, match="assumed_1ps"):
        validate_physical_time_axis(assumed_frames, require_uniform=True, purpose="Hz spectrum")


def test_fege_fig3_5_skyrmion_v1_lossless_import_and_export() -> None:
    assert FIG3_5_REPORT_PATH.is_file(), f"Expected FeGe fixture at {FIG3_5_REPORT_PATH}"
    original = json.loads(FIG3_5_REPORT_PATH.read_text(encoding="utf-8"))

    result = import_skyrmion_v1_report(FIG3_5_REPORT_PATH)
    assert result.schema == TEXTURE_SCHEMA_V1
    assert result.support.layer_index == 15
    assert len(result.frame_summaries) == 151
    assert len(result.tracks) == 151
    assert len(result.track_ids()) == 1

    by_time = {round(s.time_s * 1e10): s for s in result.tracks if s.time_s is not None}
    sample_5ns = by_time[50]
    sample_15ns = by_time[150]
    assert sample_5ns.time_s == pytest.approx(5.0e-9, rel=1e-12)
    assert sample_5ns.x_m == pytest.approx(463.7005e-9, abs=1e-13)
    assert sample_15ns.time_s == pytest.approx(15.0e-9, rel=1e-12)
    assert sample_15ns.x_m == pytest.approx(431.7653e-9, abs=1e-13)

    exported = export_skyrmion_v1_report(result)
    assert exported["schema"] == SKYRMION_SCHEMA_V1
    assert exported["source"] == "fig3_5.zarr"
    assert exported["layer"] == 15
    assert len(exported["samples"]) == 151
    assert exported == original
