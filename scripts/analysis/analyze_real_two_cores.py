"""Read-only qualification of a saved two-core Fullmag field archive."""
import argparse
from dataclasses import asdict
import json
from pathlib import Path

import numpy as np
import zarr

from fullmag.analysis.nonlinear_spectroscopy import (
    BicoherenceConfig, _three_magnon_spatial_evidence, compute_three_magnon_bicoherence,
)
from fullmag.analysis.textures import TextureConfigV1, open_texture_source, track_textures
from fullmag.analysis.textures.domain_diagnostics import population_diagnostics
from fullmag.analysis.textures.worker import execute_texture_analysis_job


def analyze(store: Path) -> dict:
    stage = "drive_opposing"
    config = {"texture_family": "skyrmion", "max_cores": 2}
    stream = open_texture_source(store, stage_id=stage, object_id="nanotrack", plane="xy", layer=0)
    result = track_textures(stream, config=TextureConfigV1(**config))
    ids = result.track_ids()
    if not result.complete or result.gaps or len(ids) != 2:
        raise ValueError("Expected two complete tracks")
    tracks = [result.get_track(tid) for tid in ids]
    times = np.array([s.time_s for s in tracks[0]])
    if any(len(t) != len(times) or not np.array_equal([s.time_s for s in t], times) for t in tracks):
        raise ValueError("Tracks are not synchronized")
    if any(s.quality != "ok" or s.unwrapped_m is None for t in tracks for s in t):
        raise ValueError("Track quality is insufficient")

    base = {"summary": {}, "raw_blocks": [], "warnings": []}
    population_diagnostics(base, result, {"msd_analysis": {}})
    msd = base["summary"]["msd_analysis"]
    blocks = {b["block_id"]: b for b in base["raw_blocks"]}
    traces = []
    for tid, t in zip(ids, tracks):
        xy = np.array([s.unwrapped_m for s in t])
        q = np.array([s.q_local for s in t], dtype=float)
        traces.append({"track_id": tid, "start_nm": (xy[0] * 1e9).tolist(),
                       "end_nm": (xy[-1] * 1e9).tolist(),
                       "net_displacement_nm": float(np.linalg.norm(xy[-1] - xy[0]) * 1e9),
                       "q_range": [float(q.min()), float(q.max())]})

    # Inspect the saved stage's actual data channels, not a synthetic proxy.
    mains = list(store.glob("run*/drive*/main.zarr"))
    if len(mains) != 1:
        raise ValueError("Select exactly one drive_opposing main.zarr")
    root = zarr.open(str(mains[0]), mode="r")
    stage_group = root["stages/stage_0000_drive_opposing"]
    field = np.asarray(stage_group["fields/m"][:])
    table = stage_group["table"]
    quantities = list(table.attrs["quantities"])
    if quantities != ["t", "mx", "my", "mz", "e_total"] or field.shape != (len(times), 9600):
        raise ValueError("Unexpected recorded field or table layout")
    m = field.reshape(len(times), -1, 3)
    table_values = np.asarray(table[:])
    if not np.allclose(m.mean(axis=1), table_values[:, 1:4], rtol=0, atol=1e-12):
        raise ValueError("Recorded field and table magnetization disagree")
    if not np.allclose(times, table_values[:, 0], rtol=0, atol=1e-18):
        raise ValueError("Track and table clocks disagree")
    # Exercise R04's spatial readout check on the actual recorded field.
    # No independent eigenmodes or verified symmetry are present in this archive.
    readout = np.zeros(m.shape[1:], dtype=float)
    readout[:, 2] = 1.0 / m.shape[1]
    measured_mz = table_values[:, 3]
    evidence = {"source_id": result.source.source_id,
                "mesh_id": result.source.manifest_meta["fdm_support"]["grid_fingerprint"],
                "symmetry": "axisymmetric", "spatial_signal": m,
                "readout_weights": readout, "modes": []}
    fft_axis = np.fft.rfftfreq(len(times), float(np.median(np.diff(times))))
    evidence_rejections = []
    for observed in (measured_mz, measured_mz + 0.1):
        try:
            _three_magnon_spatial_evidence(evidence, observed, [0], np.ones(len(times)), fft_axis)
        except ValueError as exc:
            evidence_rejections.append(str(exc))
        else:
            raise AssertionError("Missing or inconsistent spatial evidence must be rejected")
    if "spatial modes" not in evidence_rejections[0] or "readout" not in evidence_rejections[1]:
        raise AssertionError("Unexpected spatial evidence rejection")
    signal = np.array([s.unwrapped_m[0] for s in tracks[0]])
    try:
        compute_three_magnon_bicoherence(times, signal, config=BicoherenceConfig(segment_samples=32))
    except ValueError as exc:
        r04 = {"qualified": False, "reason": str(exc), "spatial_guard_rejections": evidence_rejections,
               "independent_eigenmodes_recorded": False, "drive_time_series_recorded": False}
    else:
        raise AssertionError("17 samples must not qualify a 32-sample Welch segment")
    job = {"source_path": str(store), "stage_id": stage, "object_id": "nanotrack",
           "support": {"plane": "xy", "slice_mode": "layer_index", "layer_index": 0},
           "config": config}
    try:
        execute_texture_analysis_job({**job, "operation": "bicoherence_3ms",
                                      "parameters": {"track_id": ids[0], "segment_samples": 32}})
    except ValueError as exc:
        if "insufficient_sampling" not in str(exc):
            raise
        r04["worker_rejection"] = str(exc)
    else:
        raise AssertionError("Worker must reject insufficient 3MS samples")
    try:
        execute_texture_analysis_job({**job, "operation": "bicoherence_3ms",
            "parameters": {"track_id": ids[0], "compute_bicoherence": False, "core_energy_polarity": True}})
    except ValueError as exc:
        if "core_energy" not in str(exc):
            raise
        energy = {"qualified": False, "reason": str(exc),
                  "available_global_energy_range_j": [float(table_values[:, 4].min()),
                                                      float(table_values[:, 4].max())]}
    else:
        raise AssertionError("Global energy must not substitute for core-local energy")
    return {"sample_count": len(times), "dt_ps": float(np.median(np.diff(times)) * 1e12),
            "duration_ps": float((times[-1] - times[0]) * 1e12), "field_shape": list(m.shape),
            "recorded_quantities": quantities, "tracks": traces, "msd": msd,
            "lab_msd_nm2": (np.asarray(blocks["msd_lab"]["values"]) * 1e18).tolist(),
            "comoving_msd_nm2": (np.asarray(blocks["msd_comoving"]["values"]) * 1e18).tolist(),
            "lag_ps": (np.asarray(blocks["msd_lag_times"]["values"]) * 1e12).tolist(),
            "r04": r04, "core_energy": energy}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("store", type=Path)
    args = parser.parse_args()
    print(json.dumps(analyze(args.store), indent=2, allow_nan=False))
