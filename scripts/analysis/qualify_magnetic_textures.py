#!/usr/bin/env python3
"""Measure the Python magnetic-texture analyzer on reproducible synthetic fields.

No solver is started. Each case runs in a fresh process for peak RSS measurement.
"""
from __future__ import annotations

import argparse
import json
import math
import os
from pathlib import Path
import platform
import resource
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "packages/fullmag-py/src"))

import numpy as np
from scipy.spatial import cKDTree

from fullmag.analysis.textures import TextureConfigV1, open_texture_source, track_textures
from fullmag.analysis.textures.detectors import detect_textures

NM = 1e-9


def compact_skyrmions(nx, ny, centers, h, radius, sign=1):
    """Smooth compact Néel profiles. Radius is the m_z=0 contour radius."""
    field = np.zeros((ny, nx, 3), dtype=np.float64)
    field[..., 2] = float(sign)
    cutoff = 2 * radius
    for cx, cy in centers:
        i0 = max(0, int(math.floor((cx - cutoff) / h - 0.5)))
        i1 = min(nx, int(math.ceil((cx + cutoff) / h + 0.5)))
        j0 = max(0, int(math.floor((cy - cutoff) / h - 0.5)))
        j1 = min(ny, int(math.ceil((cy + cutoff) / h + 0.5)))
        x = (np.arange(i0, i1) + 0.5) * h - cx
        y = (np.arange(j0, j1) + 0.5) * h - cy
        dx, dy = np.meshgrid(x, y)
        r = np.hypot(dx, dy)
        t = np.minimum(r / cutoff, 1.0)
        theta = math.pi * (1 - 3 * t**2 + 2 * t**3)
        st = np.sin(theta)
        safe = np.maximum(r, np.finfo(float).tiny)
        patch = field[j0:j1, i0:i1]
        patch[..., 0] = sign * st * dx / safe
        patch[..., 1] = sign * st * dy / safe
        patch[..., 2] = sign * np.cos(theta)
    return field


def frame_for(field, h):
    return next(iter(open_texture_source(field, cell_size_m=(h, h, h))))


def rss_kib():
    # Linux reports KiB, macOS bytes. Record the platform in the output.
    return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss / (1024 if sys.platform == "darwin" else 1)


def measure(field, h, centers, repeats, family="skyrmion"):
    frame = frame_for(field, h)
    config = TextureConfigV1(texture_family=family)
    baseline = rss_kib()
    times = []
    result = None
    for _ in range(repeats):
        start = time.perf_counter()
        result = detect_textures(frame, config=config)
        times.append((time.perf_counter() - start) * 1000)
    found = [d for d in result.detections if d.center_m is not None]
    errors = []
    if found and centers:
        dist, _ = cKDTree(np.asarray(centers)).query(np.asarray([d.center_m for d in found]))
        errors = np.asarray(dist).tolist()
    return {
        "grid": list(field.shape[:2]), "requested_cores": len(centers),
        "detected": len(found), "q_total": result.q_total,
        "max_center_error_nm": max(errors) / NM if errors else None,
        "median_radius_nm": float(np.median([d.radius_m / NM for d in found if d.radius_m is not None]))
            if any(d.radius_m is not None for d in found) else None,
        "quality": result.quality, "times_ms": times,
        "p95_ms": float(np.percentile(times, 95)),
        "baseline_peak_rss_kib": baseline, "peak_rss_kib": rss_kib(),
    }, result


def scale_case(count, repeats, grid512=False):
    if grid512:
        nx = ny = 512
        side = 10
        pitch = 48
        h = NM
        centers = [((16 + (i % side) * pitch + pitch / 2) * h,
                    (16 + (i // side) * pitch + pitch / 2) * h) for i in range(count)]
        radius = 10 * h
    else:
        side = math.ceil(math.sqrt(count))
        nx, ny = side * 24, math.ceil(count / side) * 24
        h = NM
        centers = [((i % side + 0.5) * 24 * h, (i // side + 0.5) * 24 * h)
                   for i in range(count)]
        radius = 5 * h
    field = compact_skyrmions(nx, ny, centers, h, radius)
    result, _ = measure(field, h, centers, repeats)
    result["case"] = "grid512" if grid512 else f"scale_{count}"
    result["reference_radius_nm"] = radius / NM
    return result


def preview_case(repeats):
    from dataclasses import replace
    from fullmag.analysis.textures.preview import detect_textures_preview
    from fullmag.analysis.textures.tracking import TextureTracker
    from fullmag.analysis.textures.models import deterministic_id

    centers = [((16 + (i % 10) * 48 + 24) * NM,
                (16 + (i // 10) * 48 + 24) * NM) for i in range(100)]
    field = compact_skyrmions(512, 512, centers, NM, 10 * NM)
    base = frame_for(field, NM)
    f0 = replace(base, sequence=0, source_time_s=0.0, time_kind="physical_s")
    f1 = replace(base, sequence=1, source_time_s=1e-12, time_kind="physical_s",
                 frame_id=deterministic_id("frm", base.frame_id, 1))
    config = TextureConfigV1(texture_family="skyrmion")
    tracker = TextureTracker(config=config, analysis_id="ana_preview_benchmark")
    first = detect_textures_preview(f0, config=config)
    state = tracker.step_detections(first, support=f0.support).next_state
    times = []
    for _ in range(repeats):
        start = time.perf_counter()
        preview = detect_textures_preview(f1, config=config)
        linked = tracker.step_detections(preview, state, support=f1.support)
        times.append((time.perf_counter() - start) * 1000)
    preview_peak = rss_kib()
    full = detect_textures(f1, config=config)
    full_by_position = np.asarray([d.center_m for d in full.detections if d.center_m is not None])
    preview_dets = [d for d in preview.detections if d.center_m is not None]
    distances, index = cKDTree(full_by_position).query(np.asarray([d.center_m for d in preview_dets]))
    full_q = [d.q_local for d in full.detections if d.center_m is not None]
    q_diff = max(abs(d.q_local - full_q[int(i)]) for d, i in zip(preview_dets, index))
    return {"case": "preview512", "grid": [512, 512], "requested_cores": 100,
            "detected": len(preview_dets), "linked_samples": len(linked.tracks),
            "q_total": preview.q_total, "full_q_total": full.q_total,
            "max_center_difference_nm": float(np.max(distances) / NM),
            "max_local_q_difference": float(q_diff), "times_ms": times,
            "p95_ms": float(np.percentile(times, 95)), "preview_peak_rss_kib": preview_peak,
            "timing_scope": "in-process detector and causal linking; excludes source, IPC and solver"}


def live_preview_case(repeats):
    from fullmag.analysis.textures.live import process_live_frame

    centers = [((16 + (i % 10) * 48 + 24) * NM,
                (16 + (i // 10) * 48 + 24) * NM) for i in range(100)]
    field = compact_skyrmions(512, 512, centers, NM, 10 * NM)
    snapshot = {
        "kind": "active_session_snapshot", "session_id": "benchmark", "session_epoch": 1,
        "monitor_id": "benchmark", "object_id": "film", "plane": "xy", "layer": 0,
        "grid": {"nx": 512, "ny": 512, "nz": 1}, "cell_size_m": [NM] * 3,
        "origin_m": [0.0] * 3, "periodic_axes": [False, False],
        "object_is_full_grid": True, "time_s": 0.0, "time_kind": "physical_s",
        "step": 0, "latest_magnetization": field.ravel().tolist(),
        "texture_family": "skyrmion", "storage_policy": "preview",
    }
    del field
    first = process_live_frame(snapshot, analysis_id="ana_live_benchmark", sequence=0)
    snapshot.update(time_s=1e-12, step=1)
    times = []
    for _ in range(repeats):
        start = time.perf_counter()
        output = process_live_frame(snapshot, first["state"], analysis_id="ana_live_benchmark", sequence=1)
        times.append((time.perf_counter() - start) * 1000)
    return {
        "case": "live_preview512", "grid": [512, 512], "requested_cores": 100,
        "detected": len(output["detections"]), "linked_samples": len(output["track_samples"]),
        "analysis_method": output["analysis_method"], "q_total": output["q_total"],
        "times_ms": times, "p95_ms": float(np.percentile(times, 95)), "peak_rss_kib": rss_kib(),
        "timing_scope": "Python live frame processing from decoded snapshot and checkpoint; excludes JSON and IPC and solver",
    }


def limited_case():
    limit = 2 * 1024**3
    soft, hard = resource.getrlimit(resource.RLIMIT_AS)
    if hard != resource.RLIM_INFINITY:
        limit = min(limit, hard)
    resource.setrlimit(resource.RLIMIT_AS, (limit, hard))
    try:
        result = scale_case(1000, 1)
        return {"case": "limited1000", "address_limit_bytes": limit, "status": "completed", "result": result}
    except (MemoryError, OSError) as exc:
        return {"case": "limited1000", "address_limit_bytes": limit, "status": "failed",
                "error": type(exc).__name__ + ": " + str(exc), "peak_rss_kib": rss_kib()}


def convergence_case():
    rows = []
    for h_nm in (4, 2, 1, 0.5):
        h = h_nm * NM
        n = round(80 * NM / h)
        center = (39.3 * NM, 40.7 * NM)
        field = compact_skyrmions(n, n, [center], h, 15 * NM)
        row, _ = measure(field, h, [center], 1)
        row["cell_nm"] = h_nm
        row["reference_radius_nm"] = 15
        rows.append(row)
    return {"case": "convergence", "rows": rows}


def signs_case():
    rows = []
    h = NM
    n = 80
    center = (40 * h, 40 * h)
    for sign in (-1, 1):
        field = compact_skyrmions(n, n, [center], h, 15 * h, sign)
        row, result = measure(field, h, [center], 1)
        row.update(kind="skyrmion", magnetization_sign=sign,
                   local_q=[d.q_local for d in result.detections])
        rows.append(row)
    x, y = np.meshgrid((np.arange(n) + 0.5) * h - center[0],
                       (np.arange(n) + 0.5) * h - center[1])
    phi = np.arctan2(y, x)
    r = np.hypot(x, y)
    for winding in (-1, 1):
        for polarity in (-1, 1):
            core = np.exp(-(r / (8 * h))**2)
            trans = np.sqrt(np.maximum(0, 1 - core**2))
            angle = winding * phi + math.pi / 2
            field = np.stack((trans * np.cos(angle), trans * np.sin(angle), polarity * core), axis=-1)
            row, result = measure(field, h, [center], 1, family="vortex")
            row.update(kind="vortex", winding=winding, polarity=polarity,
                       local_q=[d.q_local for d in result.detections],
                       detected_winding=[d.winding for d in result.detections],
                       detected_polarity=[d.polarity for d in result.detections])
            rows.append(row)
    return {"case": "signs", "rows": rows}


def motion_case():
    h = 2 * NM
    centers0 = [(25.3 * NM, 39.1 * NM), (73.2 * NM, 40.7 * NM)]
    centers1 = [(27.3 * NM, 40.1 * NM), (71.2 * NM, 39.7 * NM)]
    fields = np.stack([compact_skyrmions(50, 40, c, h, 8 * NM) for c in (centers0, centers1)])
    dt = 1e-10
    stream = open_texture_source(fields, cell_size_m=(h, h, h), times_s=[0.0, dt])
    result = track_textures(stream, config=TextureConfigV1(texture_family="skyrmion"))
    tracks = []
    for tid in result.track_ids():
        samples = sorted(result.get_track(tid), key=lambda s: s.sequence)
        tracks.append({"samples": len(samples), "start_m": samples[0].unwrapped_m,
                       "end_m": samples[-1].unwrapped_m,
                       "velocity_m_s": samples[-1].velocity_m_s})
    expected_v = np.asarray([[2 * NM / dt, NM / dt], [-2 * NM / dt, -NM / dt]])
    actual_v = sorted([t["velocity_m_s"] for t in tracks if t["samples"] == 2],
                      key=lambda v: -v[0])
    error = float(np.max(np.abs(np.asarray(actual_v) - expected_v))) if len(actual_v) == 2 else None
    return {"case": "motion", "tracks": tracks, "expected_velocity_m_s": expected_v.tolist(),
            "max_velocity_error_m_s": error}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--grid-repeats", type=int, default=3)
    parser.add_argument("--preview-repeats", type=int, default=30)
    parser.add_argument("--worker", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.grid_repeats < 1 or args.preview_repeats < 1:
        parser.error("repeat counts must be positive")
    if args.worker:
        case = args.worker
        if case.startswith("scale_"):
            out = scale_case(int(case.split("_")[1]), 1)
        elif case == "grid512":
            out = scale_case(100, args.grid_repeats, grid512=True)
        elif case == "preview512":
            out = preview_case(args.preview_repeats)
        elif case == "live_preview512":
            out = live_preview_case(args.preview_repeats)
        elif case == "limited1000":
            out = limited_case()
        elif case == "convergence":
            out = convergence_case()
        elif case == "signs":
            out = signs_case()
        elif case == "motion":
            out = motion_case()
        else:
            parser.error("unknown worker")
        print(json.dumps(out, allow_nan=False))
        return
    cases = ("convergence", "signs", "motion", "scale_1", "scale_2", "scale_100", "scale_1000",
             "grid512", "preview512", "live_preview512", "limited1000")
    env = {**os.environ, "OPENBLAS_NUM_THREADS": "1", "OMP_NUM_THREADS": "1",
           "PYTHONDONTWRITEBYTECODE": "1"}
    results = []
    for case in cases:
        cmd = [sys.executable, "-B", str(Path(__file__).resolve()), "--worker", case,
               "--grid-repeats", str(args.grid_repeats), "--preview-repeats", str(args.preview_repeats)]
        run = subprocess.run(cmd, env=env, text=True, capture_output=True, check=True)
        results.append(json.loads(run.stdout))
    print(json.dumps({"python": platform.python_version(), "platform": platform.platform(),
                      "numpy": np.__version__, "results": results}, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
