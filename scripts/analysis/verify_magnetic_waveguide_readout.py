#!/usr/bin/env python3
"""Compare the local FDM readout from a W4 analysis job with an independent Zarr read."""
import argparse
import json
from pathlib import Path
from urllib.parse import quote
from urllib.request import Request

import numpy as np
import zarr

from fullmag.analysis.nonlinear_spectroscopy import BicoherenceConfig, compute_three_magnon_bicoherence
from verify_magnetic_waveguide_modes import (
    API, FRAME_COUNT, MAX_BLOCK, RESULTS, close_array, decode_block, fingerprint, resolve_source,
    run_job, validate_manifest,
)


def read_measured_block(api, manifest, label, units):
    descriptor, = [d for d in manifest["blocks"] if d["block_id"] == label]
    if not 0 < descriptor["byte_length"] <= MAX_BLOCK:
        raise ValueError("Block exceeds transfer budget")
    path = RESULTS + quote(manifest["result_id"], safe="") + "/blocks/" + quote(label, safe="")
    headers = {"Accept": "application/octet-stream", "Cache-Control": "no-store",
               "x-fullmag-session-scope": api.scope}
    with api.opener.open(Request(api.base + path, headers=headers), timeout=30) as response:
        blob = response.read(MAX_BLOCK + 1)
        return decode_block(blob, response.headers, descriptor, label, units)


def read_w4(local):
    root = zarr.open_group(str(local), mode="r")
    m, = [a for _, a in root.arrays(recurse=True) if a.path.endswith("/fields/m")]
    h = root[m.path[:-1] + "H_drive"]
    ma, ha = dict(m.attrs), dict(h.attrs)
    geometry = ma["provenance"]["layout"]
    times = np.asarray(ma["time_s"], float)
    if (ma["quantity"] != "m" or ha["quantity"] != "H_drive" or ha["unit"] != "A/m" or
            ma["storage_layout"] != "soa_component_major" or ha["storage_layout"] != "aos_interleaved" or
            ma["component_order"] != "xyz" or ha["component_order"] != "xyz" or
            ha["provenance"]["layout"] != geometry or not np.array_equal(times, ha["time_s"]) or
            times.shape != (FRAME_COUNT,) or geometry["grid_cells"] != [200, 40, 1] or
            m.shape != (FRAME_COUNT, 24000) or h.shape != m.shape):
        raise ValueError("W4 source, component order or clock mismatch")
    # Independent direct indexing into the component-major m and interleaved H.
    ix, iy = 99, 20
    dx = geometry["cell_size"][0]
    ax = int(np.floor((-210e-9 - geometry["origin_m"][0]) / dx))
    if not 0 <= ax < 200:
        raise ValueError("W4 antenna outside the source")
    signal = np.asarray(m[:, iy*200 + ix], float)
    drive = np.asarray(h[:, 3*(iy*200 + ax)], float)
    if not np.all(np.isfinite([signal, drive])) or min(np.ptp(signal), np.ptp(drive)) <= 0:
        raise ValueError("The chosen magnetization or antenna signal is unavailable")
    return times, signal, drive


def check_screen(manifest, track_id, axis, matrix, expected):
    summary = manifest["summary"]
    binding = summary["bicoherence_evidence"]
    spectrum = manifest["bicoherence_3ms"]
    if (summary["selected_track_id"] != track_id or binding.get("signal_kind") != "recorded_readout"
            or binding.get("source_binding_verified") is not True
            or binding.get("axisymmetric_symmetry_verified") is not False
            or binding["recorded_source"]["drive"]["spatial_rank"] != 1
            or any(c.get("confirmed_3ms") is not False for c in spectrum["detected_channels"])
            or any(c.get("confirmed_3ms") is not False for c in binding["candidate_qualifications"])):
        raise ValueError("The result has unbound data or claims unsupported evidence")
    if (spectrum["segment_count"] != expected.segment_count or
            len(spectrum["detected_channels"]) != len(expected.detected_channels)):
        raise ValueError("Segment or candidate counts differ")
    close_array(axis, expected.f_axis_hz, "Bicoherence frequency axis", atol=1e-3)
    square = np.asarray(expected.bicoherence_sq).reshape(len(expected.f_axis_hz), len(expected.f_axis_hz))
    close_array(matrix, square, "Squared bicoherence", atol=1e-9, rtol=1e-7)
    return {"result_id": manifest["result_id"], "signal_kind": binding["signal_kind"],
            "drive_hash": binding["recorded_source"]["drive"]["decoded_sha256"],
            "matrix_shape": list(matrix.shape), "segment_count": spectrum["segment_count"],
            "candidates": len(spectrum["detected_channels"]), "confirmed": 0,
            "max_abs_b2_difference": float(np.max(np.abs(matrix - square)))}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--local-root", type=Path, required=True)
    parser.add_argument("--server-root", type=Path, required=True)
    parser.add_argument("--mode-evidence", type=Path, required=True, help="Output of verify_magnetic_waveguide_modes.py")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.output.exists() or not args.server_root.is_absolute() or ".." in args.server_root.parts:
        parser.error("Choose a fresh output and an absolute server root")
    local_root = args.local_root.resolve(strict=True)
    local, activation = resolve_source(local_root, local_root.parent / "activations")
    digest = fingerprint(local)
    proof = json.loads(args.mode_evidence.read_bytes())
    server = args.server_root / local.relative_to(local_root)
    api = API(args.port)
    session = api.identity()
    if (proof["schema"] != "fullmag.waveguide_w4_e2e.v1" or proof["source_sha256"] != digest or
            proof["activation"] != activation or proof["session"] != session or proof["stage_id"] != "propagate" or
            proof["server_source"] != str(server) or proof["frames"] != FRAME_COUNT):
        raise ValueError("The W4 mode measurement belongs to a different source or session")
    api.bind(session)
    track_id = proof["selection"]["track_id"]
    times, signal, drive = read_w4(local)
    config = dict(segment_samples=128, overlap_fraction=0.5, surrogate_trials=32, rng_seed=1080)
    expected = compute_three_magnon_bicoherence(times, signal, config=BicoherenceConfig(**config, min_segments=4),
                                                drive_signal=drive)
    sample = {"cell_indices_yx": [[20, 99]], "readout_weights": [[1, 0, 0]]}
    request = {"source": {"kind": "artifact_path", "path": str(server), "stage_id": "propagate"},
               "object_id": "waveguide", "analysis_device": "cpu", "operation": "bicoherence_3ms",
               "support": {"plane": "xy", "slice_mode": "midplane"},
               "parameters": {"config": {"max_cores": 8}, "track_id": track_id,
                              "segment_id": proof["selection"]["segment_id"], "recorded_readout": sample, **config}}
    manifest = validate_manifest(run_job(api, session, request, 900), digest, "bicoherence_3ms")
    axis = read_measured_block(api, manifest, "bicoherence_f_axis_hz", "Hz")
    matrix = read_measured_block(api, manifest, "bicoherence_sq_matrix", "1")
    report = check_screen(manifest, track_id, axis, matrix, expected)
    if api.identity() != session or fingerprint(local) != digest:
        raise ValueError("Source or session changed during verification")
    report.update(schema="fullmag.w4_readout_comparison.v1", source_sha256=digest, samples=len(times),
                  track_id=track_id, recorded_readout=sample, config=config)
    with args.output.open("x", encoding="utf-8") as out:
        json.dump(report, out, indent=2, allow_nan=False)
        out.write("\n")
    print("Verified the W4 local magnetization spectrum against its archive.")


if __name__ == "__main__":
    main()
