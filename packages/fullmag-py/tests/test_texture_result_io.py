"""Tests for chunk-size invariant streaming pipeline, ``<stem>.textures.zarr`` IO, resume, and stdio binary worker."""

from __future__ import annotations

import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys

import h5py
import numpy as np
import pytest
import zarr

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures.magnetic_textures.generate import make_multi_skyrmion_plane

from fullmag.analysis.textures import (
    TEXTURE_SCHEMA_V1,
    WORKER_SCHEMA_V1,
    TextureConfigV1,
    load_texture_result,
    open_texture_frames_from_array,
    open_textures,
    resolve_textures_output_path,
    run_texture_worker_stdio,
    track_textures,
)


def _directory_tree_digest(path: Path) -> dict[str, tuple[int, str]]:
    """Snapshot byte sizes and SHA-256 hashes of every file in an archive to prove zero source mutation."""
    if path.is_file():
        raw = path.read_bytes()
        return {path.name: (len(raw), hashlib.sha256(raw).hexdigest())}
    snap: dict[str, tuple[int, str]] = {}
    for fp in sorted(path.rglob("*")):
        if fp.is_file():
            raw = fp.read_bytes()
            snap[fp.relative_to(path).as_posix()] = (len(raw), hashlib.sha256(raw).hexdigest())
    return snap


def _write_two_core_zarr(z_path: Path, n_frames: int = 7) -> tuple[np.ndarray, list[float]]:
    times = [i * 0.5e-9 for i in range(n_frames)]
    planes = [
        make_multi_skyrmion_plane(
            [(45.0e-9 + 10.0 * t, 40.0e-9), (135.0e-9 - 10.0 * t, 40.0e-9)],
            nu=180,
            nv=80,
            du=1.0e-9,
            dv=1.0e-9,
            radius_m=10.0e-9,
            wall_width_m=3.0e-9,
        )
        for t in times
    ]
    data = np.stack(planes, axis=0)[:, None, :, :, :]  # (nt, 1, ny, nx, 3)
    root = zarr.open_group(str(z_path), mode="w")
    root.attrs.update(
        {
            "Nx": 180,
            "Ny": 80,
            "Nz": 1,
            "dx": 1.0e-9,
            "dy": 1.0e-9,
            "dz": 1.0e-9,
            "Tx": 180.0e-9,
            "Ty": 80.0e-9,
            "Tz": 1.0e-9,
            "run_id": "run_001",
        }
    )
    ds = root.create_dataset("m", data=data, chunks=(1, 1, 80, 180, 3), dtype="<f8")
    ds.attrs.update({"time_s": times, "component_order": "xyz"})
    return data, times


def test_chunk_size_invariance_and_zero_source_archive_mutation(tmp_path: Path) -> None:
    z_src = tmp_path / "sim.zarr"
    data, times = _write_two_core_zarr(z_src, n_frames=7)
    before_zarr_snap = _directory_tree_digest(z_src)

    # Also write an HDF5 source archive and check zero mutation
    h5_src = tmp_path / "sim.h5"
    with h5py.File(h5_src, "w") as h5f:
        dset = h5f.create_dataset("m", data=data, dtype="<f8")
        dset.attrs["Nx"], dset.attrs["Ny"], dset.attrs["Nz"] = 180, 80, 1
        dset.attrs["dx"], dset.attrs["dy"], dset.attrs["dz"] = 1e-9, 1e-9, 1e-9
        dset.attrs["time_s"] = times
        dset.attrs["component_order"] = "xyz"
    before_h5_snap = _directory_tree_digest(h5_src)

    # Causal output must be strictly invariant across chunk_size = 1, 2, 3, 7, 32!
    ref = track_textures(z_src, chunk_size=1, persist=True)
    assert ref.store_path == tmp_path / "sim.textures.zarr"
    assert ref.store_path.is_dir()
    assert ref.complete is True
    assert len(ref.track_ids()) == 2

    for c_size in (2, 3, 7, 32):
        res_c = track_textures(z_src, chunk_size=c_size)
        assert res_c.analysis_id == ref.analysis_id
        assert res_c.data_hashes == ref.data_hashes
        assert [t.to_dict() for t in res_c.tracks] == [t.to_dict() for t in ref.tracks]
        assert [e.to_dict() for e in res_c.events] == [e.to_dict() for e in ref.events]

    res_h5 = track_textures(h5_src, chunk_size=3, persist=True)
    assert res_h5.store_path == tmp_path / "sim.textures.zarr" or res_h5.complete

    # Verify neither sim.zarr nor sim.h5 was modified in any way!
    assert _directory_tree_digest(z_src) == before_zarr_snap
    assert _directory_tree_digest(h5_src) == before_h5_snap

    # Refuses writing inside source archive or path traversal
    with pytest.raises(ValueError, match="Refusing to write texture analysis inside source"):
        resolve_textures_output_path(z_src, z_src)
    with pytest.raises(ValueError, match="path traversal"):
        resolve_textures_output_path(z_src, "../escape.textures.zarr")

    # Reload via open_textures and verify packed contours & range queries
    reloaded = open_textures(tmp_path / "sim.textures.zarr")
    assert reloaded.schema == TEXTURE_SCHEMA_V1
    assert reloaded.complete is True
    assert len(reloaded.detections) == 14
    assert reloaded.detections[0].contour_uv_m is not None
    np.testing.assert_allclose(
        reloaded.detections[0].contour_uv_m,
        ref.detections[0].contour_uv_m,
        rtol=0.0,
        atol=1e-15,
    )
    sub_window = list(reloaded.iter_tracks(t_min_s=1.0e-9, t_max_s=2.0e-9))
    assert all(1.0e-9 <= (s.time_s or 0.0) <= 2.0e-9 for s in sub_window)


def test_interrupt_resume_ownership_change_and_corrupted_block_protection(tmp_path: Path) -> None:
    z_src = tmp_path / "run_resume.zarr"
    data, times = _write_two_core_zarr(z_src, n_frames=6)
    out_store = tmp_path / "run_resume.textures.zarr"

    full_ref = track_textures(
        open_texture_frames_from_array(
            data[:, 0],
            cell_size_m=(1e-9, 1e-9),
            times_s=times,
            ownership_epoch=10,
            source_label="resume_case",
        ),
        chunk_size=2,
    )

    # 1. Interrupt after 3 frames -> writes incomplete checkpoint store
    with pytest.raises(RuntimeError, match="interrupted after 3 frames"):
        track_textures(
            open_texture_frames_from_array(
                data[:, 0],
                cell_size_m=(1e-9, 1e-9),
                times_s=times,
                ownership_epoch=10,
                source_label="resume_case",
            ),
            output_path=out_store,
            chunk_size=2,
            interrupt_after_frames=3,
        )
    partial_loaded = load_texture_result(out_store)
    assert partial_loaded.complete is False
    assert len(partial_loaded.frame_summaries) == 3

    # 2. Ownership change on resume must be rejected fail-closed!
    with pytest.raises(ValueError, match="Ownership epoch changed"):
        track_textures(
            open_texture_frames_from_array(
                data[:, 0],
                cell_size_m=(1e-9, 1e-9),
                times_s=times,
                ownership_epoch=11,
                source_label="resume_case",
            ),
            output_path=out_store,
            chunk_size=2,
            resume=True,
        )

    # 3. Valid resume with matching ownership_epoch=10 finishes frames 3..5 and matches uninterrupted run!
    resumed = track_textures(
        open_texture_frames_from_array(
            data[:, 0],
            cell_size_m=(1e-9, 1e-9),
            times_s=times,
            ownership_epoch=10,
            source_label="resume_case",
        ),
        output_path=out_store,
        chunk_size=2,
        resume=True,
    )
    assert resumed.complete is True
    assert [t.to_dict() for t in resumed.tracks] == [t.to_dict() for t in full_ref.tracks]
    assert resumed.data_hashes == full_ref.data_hashes

    # 4. Subsequent failed/interrupted run MUST NOT overwrite the already completed store!
    with pytest.raises(RuntimeError, match="interrupted"):
        track_textures(
            open_texture_frames_from_array(
                data[:, 0],
                cell_size_m=(1e-9, 1e-9),
                times_s=times,
                ownership_epoch=10,
                source_label="resume_case",
            ),
            output_path=out_store,
            chunk_size=1,
            interrupt_after_frames=1,
        )
    still_complete = load_texture_result(out_store)
    assert still_complete.complete is True
    assert len(still_complete.frame_summaries) == 6

    # 5. Tampering with a stored binary JSON block triggers SHA-256 corruption detection!
    grp = zarr.open_group(str(out_store), mode="r+")
    grp["tracks"]["records_json"][0] = np.uint8(grp["tracks"]["records_json"][0] ^ 0xFF)
    with pytest.raises(ValueError, match="Corrupted texture block"):
        load_texture_result(out_store)


def test_multistage_study_joining_deduplicates_handoff_and_rejects_mismatch(tmp_path: Path) -> None:
    plane0 = make_multi_skyrmion_plane([(60e-9, 40e-9)], nu=120, nv=80, du=1e-9, dv=1e-9, radius_m=10e-9)
    plane1 = make_multi_skyrmion_plane([(70e-9, 40e-9)], nu=120, nv=80, du=1e-9, dv=1e-9, radius_m=10e-9)
    plane2 = make_multi_skyrmion_plane([(80e-9, 40e-9)], nu=120, nv=80, du=1e-9, dv=1e-9, radius_m=10e-9)

    def _write_stage(base: Path, idx: int, name: str, times_list: list[float], frames_list: list[np.ndarray], complete: bool = True) -> Path:
        st_dir = base / "main.zarr" / "stages" / f"stage_{idx:04d}_{name}"
        grp = zarr.open_group(str(st_dir), mode="w")
        (st_dir / "manifest.json").write_text(json.dumps({"stage_id": name, "complete": complete}), encoding="utf-8")
        flat = np.stack([f.reshape(-1) for f in frames_list], axis=0)
        ds = grp.create_dataset("fields/m", data=flat, dtype="<f8")
        ds.attrs.update(
            {
                "quantity": "m",
                "storage_layout": "aos_interleaved",
                "component_count": 3,
                "component_order": "xyz",
                "grid_cells": [120, 80, 1],
                "cell_size_m": [1e-9, 1e-9, 1e-9],
                "time_s": times_list,
                "provenance": {"layout": {
                    "backend": "fdm", "grid_cells": [120, 80, 1],
                    "cell_size": [1e-9, 1e-9, 1e-9], "origin_m": [0., 0., 0.],
                    "magnetic_object_id": "film", "periodic_axes": [False, False, False],
                    "active_mask_lsb0": None,
                }},
            }
        )
        return st_dir

    _write_stage(tmp_path, 0, "pulse", [0.0, 1.0e-9], [plane0, plane1])
    # Stage 2 restarts clock at 0.0 with identical switch-off frame plane1 at t_rel=0 -> deduplicated to 3 total frames [0, 1, 2 ns]!
    st_free = _write_stage(tmp_path, 1, "free", [0.0, 1.0e-9], [plane1, plane2])

    joined = open_textures(tmp_path)
    assert joined.support.object_id == "film"
    assert len(joined.source.manifest_meta["sources"]) == 2
    assert len(joined.frame_summaries) == 3
    assert [f.time_s for f in joined.frame_summaries] == pytest.approx([0.0, 1.0e-9, 2.0e-9])
    assert len(joined.tracks) == 3
    assert joined.tracks[1].vx_m_s == pytest.approx(10.0, abs=0.3)
    assert joined.tracks[2].vx_m_s == pytest.approx(10.0, abs=0.3)

    zarr.open_group(str(tmp_path / "main.zarr"), mode="a").require_group("stages")
    field = zarr.open_array(str(st_free / "fields/m"), mode="r+")
    field.attrs["time_s"] = [5e-9, 6e-9]
    selected = open_textures(tmp_path, stage_id="free", orientation_sign=-1)
    assert selected.source.path == str(tmp_path / "main.zarr")
    assert selected.source.dataset_id == "stages/stage_0001_free/fields/m"
    assert selected.support.orientation_sign == -1
    assert selected.frame_summaries[0].time_s == pytest.approx(5e-9, abs=1e-21)
    field.attrs["time_s"] = [0.0, 1e-9]

    # Discontinuous switch-off frame raises ValueError
    zarr.open_array(str(st_free / "fields/m"), mode="r+")[0, 0] = -0.99
    with pytest.raises(ValueError, match="Discontinuous magnetization"):
        open_textures(tmp_path)


def test_missing_time_and_assumed_1ps_handling_in_pipeline() -> None:
    plane = make_multi_skyrmion_plane([(60e-9, 40e-9)], nu=120, nv=80, du=1e-9, dv=1e-9, radius_m=10e-9)
    # Static single frame without timestamps succeeds with velocity=None
    static_res = track_textures(plane, cell_size_m=(1e-9, 1e-9))
    assert len(static_res.tracks) == 1
    assert static_res.tracks[0].time_s is None
    assert static_res.tracks[0].velocity_m_s is None

    # Synthetic assumed_1ps stream is rejected for physical velocity tracking
    assumed_stream = open_texture_frames_from_array(
        np.stack([plane, plane], axis=0),
        cell_size_m=(1e-9, 1e-9),
        times_s=[0.0, 1.0e-12],
        time_kind="assumed_1ps",
    )
    with pytest.raises(ValueError, match="assumed_1ps"):
        track_textures(assumed_stream)


def test_persistent_stdio_binary_worker_in_memory_and_subprocess() -> None:
    """Verify JSON-header + binary-frame worker protocol (ping, init, step_frame, ownership guard, shutdown)."""
    p0 = make_multi_skyrmion_plane(
        [(50e-9, 40e-9), (130e-9, 40e-9)],
        nu=180,
        nv=80,
        du=1e-9,
        dv=1e-9,
        radius_m=10e-9,
    )
    p1 = make_multi_skyrmion_plane(
        [(60e-9, 40e-9), (120e-9, 40e-9)],
        nu=180,
        nv=80,
        du=1e-9,
        dv=1e-9,
        radius_m=10e-9,
    )

    b0 = np.ascontiguousarray(p0, dtype="<f8").tobytes()
    b1 = np.ascontiguousarray(p1, dtype="<f8").tobytes()

    in_stream = io.BytesIO()

    def _send(hdr: dict, payload: bytes = b"") -> None:
        if payload:
            hdr = {
                **hdr,
                "payload_bytes": len(payload),
                "payload_sha256": hashlib.sha256(payload).hexdigest(),
            }
        in_stream.write((json.dumps(hdr, separators=(",", ":")) + "\n").encode("utf-8"))
        if payload:
            in_stream.write(payload)

    _send({"op": "ping"})
    # Forced GPU init must return clean structured error without crashing the persistent worker!
    _send({"op": "init", "config": {"requested_device": "gpu"}})
    _send(
        {
            "op": "init",
            "analysis_id": "ana_stdio_live",
            "source": {"source_id": "src_live_1", "source_kind": "live_session", "ownership_epoch": 7},
            "support": {
                "support_id": "sup_live_1",
                "discretization": "fdm",
                "plane": "xy",
                "grid_shape_uv": [180, 80],
                "cell_size_uv_m": [1.0e-9, 1.0e-9],
            },
            "config": {"requested_device": "auto"},
        }
    )
    _send(
        {
            "op": "step_frame",
            "ownership_epoch": 7,
            "sequence": 0,
            "source_time_s": 0.0,
            "dtype": "<f8",
            "shape": [80, 180, 3],
            "return_binary": True,
        },
        b0,
    )
    _send(
        {
            "op": "step_frame",
            "ownership_epoch": 7,
            "sequence": 1,
            "source_time_s": 1.0e-9,
            "dtype": "<f8",
            "shape": [80, 180, 3],
            "return_binary": True,
        },
        b1,
    )
    # Stale ownership epoch must be rejected with ownership_mismatch!
    _send(
        {
            "op": "step_frame",
            "ownership_epoch": 6,
            "sequence": 2,
            "source_time_s": 2.0e-9,
            "dtype": "<f8",
            "shape": [80, 180, 3],
        },
        b1,
    )
    _send({"op": "shutdown"})

    request_bytes = in_stream.getvalue()

    # Run via real Python subprocess (exact path used by Rust supervisor)
    src_root = Path(__file__).resolve().parents[1] / "src"
    env = {**os.environ, "PYTHONPATH": str(src_root)}
    proc = subprocess.run(
        [sys.executable, "-B", "-m", "fullmag.analysis.textures.worker", "--stdio"],
        input=request_bytes,
        capture_output=True,
        env=env,
        check=True,
    )

    out_reader = io.BytesIO(proc.stdout)
    responses = []
    while True:
        line = out_reader.readline()
        if not line:
            break
        hdr = json.loads(line.decode("utf-8"))
        n_bin = int(hdr.get("binary_bytes") or 0)
        bin_block = out_reader.read(n_bin) if n_bin > 0 else b""
        if n_bin > 0:
            assert hashlib.sha256(bin_block).hexdigest() == hdr["binary_sha256"]
        responses.append((hdr, bin_block))

    assert len(responses) == 7
    assert responses[0][0]["op"] == "pong" and responses[0][0]["schema"] == WORKER_SCHEMA_V1
    assert responses[1][0]["ok"] is False and "Forced GPU" in responses[1][0]["message"]
    assert responses[2][0]["ok"] is True and responses[2][0]["resolved_device"] == "cpu"
    assert responses[3][0]["ok"] is True and len(responses[3][0]["tracks"]) == 2
    assert responses[4][0]["ok"] is True and len(responses[4][0]["tracks"]) == 2

    # Decode binary float64x8 overlay block from frame 1 -> velocities +10 and -10 m/s!
    arr_bin = np.frombuffer(responses[4][1], dtype="<f8").reshape((2, 8))
    vxs = sorted(float(v) for v in arr_bin[:, 4])
    assert vxs[0] == pytest.approx(-10.0, abs=0.3)
    assert vxs[1] == pytest.approx(+10.0, abs=0.3)

    assert responses[5][0]["ok"] is False and responses[5][0]["error_code"] == "ownership_mismatch"
    assert responses[6][0]["ok"] is True and responses[6][0]["op"] == "shutdown"


def test_unified_analysis_exports_and_worker_all_operations_dispatch(tmp_path: Path) -> None:
    """Verify Wave 2 unified `fullmag.analysis` exports and worker dispatch across batch ops + PPTX."""
    import fullmag as fm
    import fullmag.analysis as fma
    from fullmag.analysis.textures.worker import execute_texture_analysis_job

    for sym in (
        "detect_textures",
        "track_textures",
        "open_textures",
        "TextureTracker",
        "import_skyrmion_v1_report",
        "export_skyrmion_v1_report",
        "analyze_lattice",
        "analyze_vortex_array",
        "analyze_collective_modes",
        "project_trajectory_to_waveguide",
        "analyze_skyrmion_hall_angle_v1",
        "analyze_waveguide_scattering",
        "analyze_waveguide",
        "align_waveguide_control_protocol",
        "analyze_moving_texture_scattering",
        "classify_topological_modes",
        "compute_circular_dichroism_spectrum",
        "track_mode_branches_and_anticrossings",
        "track_modal_branches_and_avoided_crossings",
        "fit_thiele_trajectory",
        "compute_hilbert_instantaneous_frequency",
        "compute_hilbert_instantaneous_backbone",
        "analyze_driven_frc_backbone",
        "compute_three_magnon_bicoherence",
        "export_topological_excitation_pptx",
        "verify_pptx_integrity",
    ):
        assert hasattr(fma, sym), f"Missing {sym} on fullmag.analysis"
        assert hasattr(fm.analysis, sym), f"Missing {sym} on fm.analysis"

    fege_json = (
        Path(__file__).resolve().parents[3]
        / "public_docs"
        / "site"
        / "_static"
        / "tutorials"
        / "skyrmion-fege"
        / "fig3_5.skyrmion.json"
    )

    results = {}
    geometry = {"origin_m": [0.0, 0.0], "direction": [1.0, 0.0],
                "length_m": 1.0e-6, "width_m": 2.0e-6}
    for op_name in ("track", "lattice", "collective", "waveguide", "thiele_fit", "bicoherence_3ms", "classify_modes"):
        out = execute_texture_analysis_job(
            {"operation": op_name, "source_path": str(fege_json),
             "cache_key": f"cache_{op_name}_001", "parameters": {"waveguide": geometry}}
        )
        assert out["ok"] is True
        assert out["operation"] == op_name
        # Lattice analysis returns a spatial snapshot, without duplicating
        # the trajectory in the JSON control response.
        assert len(out["samples"]) == (0 if op_name == "lattice" else 151)
        results[op_name] = out

    assert results["waveguide"]["summary"]["selected_track_id"] == results["track"]["tracks"][0]["track_id"]
    assert results["lattice"]["summary"]["site_count"] == 1
    assert "mode_classification" not in results["classify_modes"]
    assert any("insufficient_reference" in w for w in results["classify_modes"]["warnings"])

    pptx_out = tmp_path / "worker_deck.pptx"
    pptx_res = execute_texture_analysis_job({
        **results["track"], "operation": "export_pptx", "output_path": str(pptx_out),
        "theme": "publication_light", "title": "Unified Worker Verification",
        "include_sections": ["title_provenance", "tracks"],
    })
    assert pptx_res["ok"] is True
    assert pptx_out.is_file()
    assert pptx_res["slide_count"] >= 2


def test_worker_cross_layer_contracts_bicoherence_short_snapshot_events_and_cli_aliases(
    tmp_path: Path,
) -> None:
    """Regression suite for cross-layer API v2 worker contracts (#33 items 1-4)."""
    import math
    from fullmag.analysis.textures import open_texture_source, open_textures
    from fullmag.analysis.textures.worker import execute_texture_analysis_job, main as worker_main

    # 1. Require four independent Welch segments of at least 32 samples.
    for n_samples in (48, 64, 72, 95):
        inline_traj = {
            "schema_version": "fullmag.skyrmion.v1",
            "samples": [
                {
                    "time_s": idx * 5.0e-11,
                    "x_m": 50.0e-9 + 2.0e-9 * math.sin(2.0 * math.pi * 2.0e9 * idx * 5.0e-11),
                    "y_m": 50.0e-9 + 2.0e-9 * math.cos(2.0 * math.pi * 2.0e9 * idx * 5.0e-11),
                    "q": -1.0,
                }
                for idx in range(n_samples)
            ],
        }
        job = {
            "operation": "bicoherence_3ms",
            "inline_payload": inline_traj,
            "cache_key": f"bic_short_{n_samples}",
            "parameters": {"surrogate_trials": 8},
        }
        if n_samples < 80:
            with pytest.raises(ValueError, match="ERR_CODE:insufficient_sampling"):
                execute_texture_analysis_job(job)
        else:
            bic_out = execute_texture_analysis_job(job)
            assert bic_out["ok"] is True
            assert bic_out["bicoherence_3ms"]["frequency_count"] >= 17

    short_traj = {
        "schema_version": "fullmag.skyrmion.v1",
        "samples": [
            {"time_s": idx * 5.0e-11, "x_m": 50.0e-9, "y_m": 50.0e-9, "q": -1.0}
            for idx in range(30)
        ],
    }
    with pytest.raises(ValueError, match="ERR_CODE:insufficient_sampling"):
        execute_texture_analysis_job(
            {
                "operation": "bicoherence_3ms",
                "inline_payload": short_traj,
                "cache_key": "bic_too_short",
            }
        )

    # 2. active_session_snapshot inline_payload across open_texture_source, open_textures, detect & track
    plane = make_multi_skyrmion_plane(
        [(32.0e-9, 32.0e-9)],
        nu=32,
        nv=32,
        du=2.0e-9,
        dv=2.0e-9,
        radius_m=10.0e-9,
        wall_width_m=3.0e-9,
    )
    active_snap = {
        "kind": "active_session_snapshot",
        "session_id": "sess-1",
        "session_epoch": 1,
        "scene_revision": 2,
        "field_revision": 3,
        "latest_magnetization": plane.reshape(-1).tolist(),
        "grid": {"nx": 32, "ny": 32, "nz": 1},
        "cell_size_m": [2.0e-9, 2.0e-9, 2.0e-9],
        "origin_m": [0.0, 0.0, 0.0],
        "periodic_axes": [False, False],
        "object_id": "film",
        "object_is_full_grid": True,
        "plane": "xy",
        "layer": 0,
        "step": 12,
        "time_s": None,
    }
    snap_stream = open_texture_source(active_snap)
    snap_frames = list(snap_stream)
    assert len(snap_frames) == 1
    assert snap_frames[0].magnetization.shape == (32, 32, 3)

    snap_tex = open_textures(active_snap)
    assert len(snap_tex.detections) == 1

    det_job = execute_texture_analysis_job(
        {"operation": "detect", "inline_payload": active_snap, "cache_key": "snap_det_01"}
    )
    assert det_job["ok"] is True
    assert det_job["detection_count"] == 1

    # 3. Static / timeless frames emit finite float t_begin_s & t_end_s on events (Rust TextureEventSummaryV2)
    trk_job = execute_texture_analysis_job(
        {"operation": "track", "inline_payload": active_snap, "cache_key": "snap_trk_01"}
    )
    assert trk_job["ok"] is True

    timeless_zarr = tmp_path / "timeless_birth.zarr"
    uniform_plane = np.zeros_like(plane)
    uniform_plane[..., 2] = 1.0
    timeless_data = np.stack([uniform_plane, plane], axis=0)[:, None, :, :, :]
    tz_root = zarr.open_group(str(timeless_zarr), mode="w")
    tz_root.attrs.update({"Nx": 32, "Ny": 32, "Nz": 1, "dx": 2.0e-9, "dy": 2.0e-9, "dz": 2.0e-9})
    tz_root.create_dataset("m", data=timeless_data, dtype="<f8")
    birth_job = execute_texture_analysis_job(
        {
            "operation": "detect",
            "source_path": str(timeless_zarr),
            "cache_key": "timeless_det_01",
        }
    )
    assert birth_job["ok"] is True
    # Run timeless tracking via relaxation_iteration (allowed for tracking without velocity)
    tz_root["m"].attrs["time_kind"] = "relaxation_iteration"
    relax_trk = execute_texture_analysis_job(
        {
            "operation": "lattice",
            "source_path": str(timeless_zarr),
            "cache_key": "timeless_lat_01",
            "config": {"require_physical_time_for_velocity": False},
        }
    )
    assert relax_trk["ok"] is True
    # Iteration indices are not physical seconds. The API reports the omitted
    # event as a projection gap rather than inventing timestamps.
    assert relax_trk["events"] == []
    assert any(g.get("reason") == "missing_event_time" for g in relax_trk["gaps"])
    assert relax_trk["is_complete"] is False

    # 4. CLI flag aliases (--job-spec / --output AND --job-json / --output-json) + assumed_1ps exit code 3
    spec_file = tmp_path / "job_spec.json"
    out_file_a = tmp_path / "out_a.json"
    out_file_b = tmp_path / "out_b.json"
    spec_file.write_text(
        json.dumps({"operation": "track", "inline_payload": active_snap, "cache_key": "cli_01"}),
        encoding="utf-8",
    )
    assert worker_main(["--job-spec", str(spec_file), "--output", str(out_file_a)]) == 0
    assert worker_main(["--job-json", str(spec_file), "--output-json", str(out_file_b)]) == 0
    assert json.loads(out_file_a.read_text(encoding="utf-8"))["ok"] is True
    assert json.loads(out_file_b.read_text(encoding="utf-8"))["ok"] is True

    assumed_spec = tmp_path / "assumed_spec.json"
    assumed_spec.write_text(
        json.dumps(
            {
                "operation": "track",
                "inline_payload": {
                    "schema_version": "fullmag.skyrmion.v1",
                    "time_kind": "assumed_1ps",
                    "samples": [{"time_s": 0.0, "x_m": 10e-9, "y_m": 10e-9, "q": -1.0}],
                },
                "cache_key": "cli_assumed",
            }
        ),
        encoding="utf-8",
    )
    assert worker_main(["--job-spec", str(assumed_spec)]) == 3


