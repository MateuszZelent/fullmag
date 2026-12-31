#!/usr/bin/env python3
"""Measure what saved magnetic-texture fields can support without a solver run.

The temporal Fourier maps are diagnostic responses in a fixed spatial window.
They are not eigenmodes or proof of a stationary equilibrium.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
CASES = {
    "cpu_two_cores": ("two_cores_cpu_live", "drive_opposing", "nanotrack", 2),
    "gpu_short": ("fdm_gpu", "dynamics", "film", 1),
}
MIN_MODE_FRAMES = 8


def clock_summary(times):
    t = np.asarray(times, dtype=float)
    if (t.ndim != 1 or len(t) < 2 or not np.all(np.isfinite(t))
            or np.any(np.diff(t) < 0) or not np.any(np.diff(t) > 0)):
        raise ValueError("A finite, nondecreasing physical clock with positive span is required")
    dt = float(np.median(np.diff(t)))
    if dt <= 0:
        raise ValueError("The physical clock must have a positive median interval")
    uniform = bool(np.all(np.diff(t) > 0) and np.allclose(np.diff(t), dt, rtol=1e-5, atol=1e-20))
    return {"frames": len(t), "start_s": float(t[0]), "end_s": float(t[-1]),
            "span_s": float(t[-1] - t[0]), "median_dt_s": dt, "uniform": uniform,
            "min_dt_s": float(np.min(np.diff(t))), "max_dt_s": float(np.max(np.diff(t))),
            "nyquist_hz": 0.5 / dt if uniform else None,
            "dft_bin_hz": 1 / (len(t) * dt) if uniform else None,
            "inverse_span_hz": 1 / float(t[-1] - t[0])}


def spectral_samples(times, values):
    """Collapse identical endpoint duplicates and resample only small clock jitter.

    The caller retains the original clock. No extrapolation is permitted.
    """
    t = np.asarray(times, dtype=float)
    a = np.asarray(values, dtype=float)
    clock = clock_summary(t)
    if a.shape[0] != len(t) or not np.all(np.isfinite(a)):
        raise ValueError("Values must be finite and match the physical clock")
    dt = clock["median_dt_s"]
    keep = [0]
    for i in range(1, len(t)):
        if t[i] - t[keep[-1]] < dt * 1e-6:
            scale = max(float(np.max(np.abs(a[keep[-1]]))), 1e-40)
            if float(np.max(np.abs(a[i] - a[keep[-1]]))) > 1e-10 * scale:
                return None, None, {"status": "conflicting_duplicate_times"}
        else:
            keep.append(i)
    t, a = t[keep], a[keep]
    if len(t) < MIN_MODE_FRAMES:
        return None, None, {"status": "insufficient_samples", "duplicates_removed": len(times) - len(t)}
    spacing = np.diff(t)
    dt = float(np.median(spacing))
    jitter = float(np.max(np.abs(spacing - dt)) / dt)
    info = {"duplicates_removed": len(times) - len(t), "max_relative_dt_deviation": jitter}
    if jitter > 0.01:
        return None, None, dict(info, status="irregular_clock")
    if jitter > 1e-5:
        grid = np.linspace(t[0], t[-1], len(t))
        flat = a.reshape(len(t), -1)
        a = np.stack([np.interp(grid, t, flat[:, j]) for j in range(flat.shape[1])], axis=-1).reshape(a.shape)
        t = grid
        info["status"] = "linearly_resampled"
    else:
        info["status"] = "uniform"
    return t, a, info


def trajectory_spectrum(times, xy):
    """Diagnostic Hann-windowed spectrum after removing a linear trend."""
    clock = clock_summary(times)
    t = np.asarray(times, dtype=float)
    xy = np.asarray(xy, dtype=float)
    if xy.shape != (len(t), 2) or not np.all(np.isfinite(xy)):
        raise ValueError("Positions must be finite x/y pairs on the recorded clock")
    t, xy, sampling = spectral_samples(t, xy)
    if t is None:
        return {"clock": clock, "sampling": sampling, "status": "insufficient_uniform_samples", "peak_hz": None}
    clock = clock_summary(t)
    design = np.column_stack((np.ones(len(t)), (t - t[0]) / clock["span_s"]))
    residual = xy - design @ np.linalg.lstsq(design, xy, rcond=None)[0]
    power = np.sum(np.abs(np.fft.rfft(residual * np.hanning(len(t))[:, None], axis=0))**2, axis=1)
    if np.max(power[1:]) <= np.finfo(float).eps**2 * max(float(np.sum(xy**2)), 1e-40):
        return {"clock": clock, "status": "no_resolved_motion", "peak_hz": None}
    k = int(np.argmax(power[1:]) + 1)
    return {"clock": clock, "sampling": sampling, "status": "diagnostic_only", "peak_hz": k * clock["dft_bin_hz"],
            "peak_bin": k, "cycles_in_span": k * clock["span_s"] * clock["dft_bin_hz"],
            "method": "linear detrend, Hann window, summed x/y power"}


def find_store(directory, stem, stage):
    root = directory / (stem + ".zarr")
    candidates = []
    for manifest in sorted(root.glob("run-live-*/*/main.zarr/stages/*/manifest.json")):
        data = json.loads(manifest.read_text(encoding="utf-8"))
        if data.get("stage_id") == stage and data.get("complete") is True:
            candidates.append(manifest.parents[2])
    if len(candidates) != 1:
        raise ValueError(f"{root}: expected one completed {stage} store, found {len(candidates)}")
    return candidates[0]


def local_response(frames, times, x, y, center, radius_m=26e-9):
    """Extract the strongest positive temporal Fourier bin in a fixed local ROI."""
    clock = clock_summary(times)
    data = np.asarray(frames, dtype=float)
    if data.shape != (len(times), len(y), len(x), 3) or not np.all(np.isfinite(data)):
        raise ValueError("Expected finite time/y/x/3 magnetization")
    ix = np.flatnonzero(np.abs(x - center[0]) <= radius_m)
    iy = np.flatnonzero(np.abs(y - center[1]) <= radius_m)
    if len(ix) < 8 or len(iy) < 8:
        return {"status": "insufficient_spatial_support", "clock": clock}, None
    if (center[0] - x[0] < radius_m or x[-1] - center[0] < radius_m
            or center[1] - y[0] < radius_m or y[-1] - center[1] < radius_m):
        return {"status": "truncated_local_window", "clock": clock}, None
    crop = data[:, iy[0]:iy[-1]+1, ix[0]:ix[-1]+1, :]
    t, crop, sampling = spectral_samples(times, crop)
    if t is None:
        return {"status": "insufficient_uniform_samples", "clock": clock, "sampling": sampling}, None
    clock = clock_summary(t)
    # np.fft.rfft uses exp(-i wt). Its positive-bin coefficient reconstructs
    # a real signal with exp(+i wt), matching the classifier convention.
    coeff = 2 * np.fft.rfft(crop - crop.mean(axis=0), axis=0) / len(t)
    power = np.sum(np.abs(coeff)**2, axis=(1, 2, 3))
    # Exclude DC and the Nyquist bin, whose complex phase is not identifiable.
    stop = len(power) - (1 if len(t) % 2 == 0 else 0)
    if stop <= 1 or not np.any(power[1:stop] > np.finfo(float).eps**2 * max(crop.size, 1)):
        return {"status": "no_resolved_response", "clock": clock}, None
    k = int(np.argmax(power[1:stop]) + 1)
    record = {"status": "diagnostic_only", "clock": clock, "sampling": sampling, "peak_bin": k,
              "peak_hz": k * clock["dft_bin_hz"], "cycles_in_span": k * clock["span_s"] * clock["dft_bin_hz"],
              "positive_bin_power": float(power[k]), "x_cells": len(ix), "y_cells": len(iy),
              "fixed_center_xy_m": list(center), "phasor": "exp_plus_i_omega_t",
              "method": "mean-subtracted rectangular-window temporal DFT, fixed ROI"}
    return record, (crop[0], coeff[k], x[ix], y[iy])


def classify_response(payload, frequency):
    from fullmag.analysis.topological_modes import (
        TopologicalModeConfig, TopologicalModeInput, classify_topological_modes,
    )
    from fullmag.analysis.textures_driven import compute_rf_selection_and_modal_diagnostics

    m0, mode, x, y = payload
    # The reference frame is not certified equilibrated. The tracked center is
    # supplied by the caller through the coordinates of the crop's center.
    center = (float((x[0] + x[-1]) / 2), float((y[0] + y[-1]) / 2))
    cfg = TopologicalModeConfig(center_mode="manual", center_xy_m=center, r_max_m=24e-9,
                                aperture_radius_m=12e-9, m_max=4, n_r=48, n_phi=96,
                                include_profiles=False)
    result = classify_topological_modes(
        [TopologicalModeInput("temporal_dft_peak", frequency, mode, source_kind="phase_reconstruction")],
        equilibrium=m0, x_coords_m=x, y_coords_m=y, config=cfg)
    inv = result.texture_invariants
    m = result.modes[0]
    rf = compute_rf_selection_and_modal_diagnostics(mode, frequency_hz=frequency, equilibrium_m0=m0,
                                                  q_top=inv.Q)
    return {"reference_is_verified_equilibrium": False,
            "reference_topology": {"Q": inv.Q, "trust": inv.trust, "texture_class": inv.texture_class},
            "harmonic_diagnostic": {"m": m.m, "n_r": m.n_r, "n_z": m.n_z,
                "rotary_sense": m.rotary_sense, "purity": m.purity,
                "status": m.classification_status, "ring_coverage": m.ring_coverage,
                "core_localization_eta": m.core_localization_eta},
            "warnings": list(result.warnings),
            "rf_overlap_diagnostic": {"veff_ratio": rf.veff_ratio, "ipr": rf.ipr,
                                      "uniform_field_weights": {
                                          key: float(getattr(rf.rf_coupling, key))
                                          for key in ("eta_x", "eta_y", "eta_z", "eta_plus", "eta_minus")},
                                      "blocked_observables": list(rf.blocked_observables)}}


def store_sha256(store):
    """Hash the exact store contents, including relative names and file lengths."""
    digest = hashlib.sha256()
    for path in sorted(store.rglob("*"), key=lambda p: p.relative_to(store).as_posix()):
        if path.is_symlink():
            raise ValueError(f"Store contains a symlink: {path}")
        if path.is_file():
            name = path.relative_to(store).as_posix().encode("utf-8")
            digest.update(len(name).to_bytes(8, "little"))
            digest.update(name)
            digest.update(path.stat().st_size.to_bytes(8, "little"))
            with path.open("rb") as file:
                for chunk in iter(lambda: file.read(1024 * 1024), b""):
                    digest.update(chunk)
    return digest.hexdigest()


def measure_case(directory, name):
    from fullmag.analysis.textures import open_texture_source, track_textures, TextureConfigV1

    stem, stage, object_id, max_cores = CASES[name]
    store = find_store(directory, stem, stage)
    stream = open_texture_source(store, stage_id=stage, object_id=object_id, plane="xy", layer=0)
    nx, ny = stream.support.grid_shape_uv
    if stream.frame_count is not None and stream.frame_count * nx * ny * 3 > 30_000_000:
        raise ValueError("Field series exceeds the lightweight analysis limit")
    frames = list(stream)
    if not frames or any(f.time_kind != "physical_s" or f.source_time_s is None or
                         f.magnetization is None for f in frames):
        raise ValueError(f"{name}: missing physical times or field frames")
    if len(frames) * np.asarray(frames[0].magnetization).size > 30_000_000:
        raise ValueError("Field series exceeds the lightweight analysis limit")
    times = np.array([f.source_time_s for f in frames])
    clock = clock_summary(times)
    support = stream.support
    if support.discretization != "fdm" or support.plane != "xy" or support.orientation_sign != 1:
        raise ValueError("This diagnostic requires an unflipped FDM xy plane")
    nx, ny = support.grid_shape_uv
    dx, dy = support.cell_size_uv_m
    x = support.origin_m[0] + (np.arange(nx) + 0.5) * dx
    y = support.origin_m[1] + (np.arange(ny) + 0.5) * dy
    cfg = TextureConfigV1(texture_family="skyrmion", max_cores=max_cores)
    result = track_textures(stream, config=cfg)
    tracks = []
    for track_id in result.track_ids():
        track = result.get_track(track_id)
        valid = [s for s in track if s.time_s is not None and s.unwrapped_m is not None and s.quality == "ok"]
        q = [float(s.q_local) for s in valid if s.q_local is not None and np.isfinite(s.q_local)]
        entry = {"track_id": track_id, "samples": len(track), "valid_samples": len(valid),
                 "Q_first": q[0] if q else None, "Q_last": q[-1] if q else None}
        if len(valid) >= 2:
            tt = np.array([s.time_s for s in valid])
            xy = np.array([s.unwrapped_m[:2] for s in valid])
            entry["trajectory"] = trajectory_spectrum(tt, xy)
            response, payload = local_response([f.magnetization for f in frames], times, x, y, xy[0])
            entry["local_response"] = response
            if payload is not None:
                try:
                    entry["classification"] = classify_response(payload, response["peak_hz"])
                except (ValueError, FloatingPointError) as exc:
                    entry["classification"] = {"status": "unavailable", "reason": str(exc)}
        tracks.append(entry)
    return {"source": str(store.relative_to(directory)), "store_sha256": store_sha256(store),
            "field_source_id": stream.source.source_id,
            "stage_id": stage, "object_id": object_id, "layer": 0,
            "clock": clock, "tracks": tracks,
            "dichroism": {"status": "unavailable",
                          "reason": "No matched independent x/y complex drive responses or full susceptibility tensor."},
            "excitation": {"status": "unverified",
                           "reason": "A Fourier response and uniform-field overlaps do not establish driven excitation."},
            "limitations": ["Reference frame is not verified as equilibrium.",
                            "Fixed-window Fourier maps include translation and relaxation.",
                            "No eigenvalue solve, independent drive pair, or convergence study."]}


def measure_legacy(path):
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("schema") != "fullmag.skyrmion.v1":
        raise ValueError("Expected fullmag.skyrmion.v1 trajectory")
    samples = [s for s in data["samples"] if s.get("status") == "ok"
               and all(s.get(k) is not None for k in ("time_s", "x_m", "y_m"))]
    result = trajectory_spectrum([s["time_s"] for s in samples], [[s["x_m"], s["y_m"]] for s in samples])
    return {"source": str(path.relative_to(ROOT)) if path.is_relative_to(ROOT) else str(path),
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
            "recorded_samples": len(data["samples"]), "accepted_samples": len(samples),
            "trajectory": result, "spatial_modes": "unavailable_trajectory_only",
            "dichroism": "unavailable_no_paired_drives"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qualification-dir", type=Path, default=ROOT / "examples/magnetic_textures/qualification")
    parser.add_argument("--trajectory", type=Path,
                        default=ROOT / "public_docs/site/_static/tutorials/skyrmion-fege/fig3_5.skyrmion.json")
    parser.add_argument("--output", type=Path, required=True, help="New JSON report")
    args = parser.parse_args()
    if args.output.exists():
        parser.error("Use a new output file")
    report = {"schema": "fullmag.magnetic_texture_mode_input_audit.v1",
              "cases": {name: measure_case(args.qualification_dir, name) for name in CASES},
              "legacy_trajectory": measure_legacy(args.trajectory)}
    with args.output.open("x", encoding="utf-8") as file:
        json.dump(report, file, indent=2, allow_nan=False)
        file.write("\n")
    print(args.output)


if __name__ == "__main__":
    main()
