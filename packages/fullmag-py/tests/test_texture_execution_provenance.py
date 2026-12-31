"""Recorded solver execution must survive source selection, API projection and reports."""
import json
from pathlib import Path
import zipfile

import numpy as np
import pytest
import zarr

from fullmag.analysis.textures.sources import (
    _source_manifest_meta, execution_provenance_from_meta, open_texture_frames_from_zarr,
)
from fullmag.analysis.textures.storage import load_texture_result
from fullmag.analysis.textures.worker import execute_texture_analysis_job


def resolution(device):
    lane = {"backend": "fdm", "device": device, "precision": "double", "mode": "strict"}
    return {"authored_request": lane, "effective_request": lane, "resolved_execution": lane,
            "fallback_occurred": False, "fallback_reason": None, "resolution_mode": "exact"}


def write_source(path):
    root = zarr.open_group(str(path), mode="w")
    root.attrs.update({"completion_stage_identity": {"stage_id": "other"},
                       "provenance": {"execution_resolution": resolution("cpu")}})
    data = np.zeros((2, 1, 8, 8, 3))
    data[..., 2] = 1
    ds = root.create_dataset("stages/stage_0000_drive/fields/m", data=data)
    ds.attrs.update({
        "dimension_order": ["sample", "z", "y", "x", "component"],
        "time_s": [0., 1e-12], "component_order": "xyz",
        "completion_stage_identity": {"stage_id": "drive"},
        "provenance": {"execution_resolution": resolution("gpu"),
                       "execution_engine": "cuda_fdm",
                       "build_identity": {"git_commit": "a" * 40}},
    })
    root.attrs.update({"Nx": 8, "Ny": 8, "Nz": 1, "dx": 2e-9, "dy": 2e-9, "dz": 2e-9})


def test_stage_evidence_survives_zarr_zip_worker_and_persist(tmp_path):
    path = tmp_path / "source.zarr"
    write_source(path)
    archive = tmp_path / "source.zarr.zip"
    with zipfile.ZipFile(archive, "w") as out:
        for member in path.rglob("*"):
            if member.is_file():
                out.write(member, member.relative_to(path).as_posix())
    for source in (path, archive):
        stream = open_texture_frames_from_zarr(source, stage_id="drive")
        evidence = stream.source.manifest_meta["source_execution_provenance"]
        assert evidence["attribute_path"] == "stages/stage_0000_drive/fields/m/.zattrs"
        assert evidence["execution_engine"] == "cuda_fdm"
        assert execution_provenance_from_meta(stream.source.manifest_meta)["resolved_execution"]["device"] == "gpu"
        job = execute_texture_analysis_job({"operation": "detect", "source_path": str(source), "stage_id": "drive"})
        assert job["manifest"]["provenance"]["requested_execution"]["device"] == "gpu"
        assert job["manifest"]["provenance"]["resolved_execution"]["device"] == "gpu"
        assert job["summary"]["source_execution_provenance"] == evidence
    output = tmp_path / "result.textures.zarr"
    job = execute_texture_analysis_job({"operation": "track", "source_path": str(archive),
                                        "stage_id": "drive", "output_path": str(output)})
    assert job["manifest"]["provenance"]["resolved_execution"]["device"] == "gpu"
    stored = load_texture_result(output)
    assert stored.provenance["source_execution_provenance"]["execution_engine"] == "cuda_fdm"
    assert stored.provenance["resolved_execution"]["device"] == "gpu"


def test_no_borrowing_root_or_inventing_fallback_lossiness(tmp_path):
    path = tmp_path / "source.zarr"
    write_source(path)
    root = zarr.open_group(str(path), mode="a")
    ds = root["stages/stage_0000_drive/fields/m"]
    del ds.attrs["provenance"]
    meta = _source_manifest_meta(root, "stages/stage_0000_drive/fields/m", layout="test", shape=(2, 1, 8, 8, 3))
    assert "source_execution_provenance" not in meta
    ds.attrs["provenance"] = {"execution_resolution": {**resolution("cpu"), "fallback_occurred": True}}
    meta = _source_manifest_meta(root, "stages/stage_0000_drive/fields/m", layout="test", shape=(2, 1, 8, 8, 3))
    projected = execution_provenance_from_meta(meta)
    assert projected["requested_execution"]["device"] == "cpu"
    assert "resolved_execution" not in projected
    assert projected["source_execution_provenance"]["execution_resolution"]["fallback_occurred"] is True


def test_nested_managed_store_and_identity_mismatch(tmp_path):
    root = zarr.open_group(str(tmp_path / "bundle.zarr"), mode="w")
    prefix = "run-live-123/drive-attempt-1/main.zarr/stages/stage_0000_drive/fields/m"
    ds = root.create_dataset(prefix, data=np.zeros((1, 3)))
    ds.attrs.update({"completion_stage_identity": {"stage_id": "drive"},
                     "provenance": {"execution_resolution": resolution("cpu")}})
    meta = _source_manifest_meta(root, prefix, layout="test", shape=(1, 3))
    assert meta["source_execution_provenance"]["attribute_path"] == prefix + "/.zattrs"
    ds.attrs["completion_stage_identity"] = {"stage_id": "other"}
    with pytest.raises(ValueError, match="stage identity"):
        _source_manifest_meta(root, prefix, layout="test", shape=(1, 3))


def test_report_notes_preserve_recorded_evidence(tmp_path):
    from fullmag.analysis.textures.report_job import export_texture_report
    source = tmp_path / "source.zarr"
    write_source(source)
    job = execute_texture_analysis_job({"operation": "detect", "source_path": str(source), "stage_id": "drive"})
    manifest = {**job["manifest"], "result_id": "r", "operation": "detect", "summary": job["summary"]}
    deck = tmp_path / "report.pptx"
    export_texture_report({"manifest": manifest, "output_path": str(deck), "include_sections": ["title_provenance"]})
    with zipfile.ZipFile(deck) as ppt:
        notes = b"".join(ppt.read(p) for p in ppt.namelist() if p.startswith("ppt/notesSlides/notesSlide"))
        assert b"cuda_fdm" in notes and b"source_execution_provenance" in notes


def test_portable_result_zip_round_trip_and_protection(tmp_path):
    from fullmag.analysis.textures import export_texture_result_zip, open_textures

    source = tmp_path / "source.zarr"
    write_source(source)
    result = tmp_path / "result.textures.zarr"
    execute_texture_analysis_job({"operation": "track", "source_path": str(source),
                                 "stage_id": "drive", "output_path": str(result)})
    portable = tmp_path / "result.textures.zarr.zip"
    assert export_texture_result_zip(result, portable) == portable
    zipped = open_textures(portable, stage_id="drive")
    assert zipped.provenance["resolved_execution"]["device"] == "gpu"
    assert zipped.source.manifest_meta["source_execution_provenance"]["execution_engine"] == "cuda_fdm"
    with pytest.raises(FileExistsError):
        export_texture_result_zip(result, portable)
    with pytest.raises(ValueError, match="outside"):
        export_texture_result_zip(result, result / "nested.zip")
    linked = result / "unexpected-link"
    linked.symlink_to(source)
    with pytest.raises(ValueError, match="Symbolic links"):
        export_texture_result_zip(result, tmp_path / "unsafe.zip")
