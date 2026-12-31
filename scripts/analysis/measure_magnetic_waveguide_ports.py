#!/usr/bin/env python3
"""Measure conditional directional field amplitudes in an existing W0–W5 series.

This is a two-wave field fit, not a power/force or causal calibration.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import sys

import numpy as np


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def calibration(forward, reverse, frequency, recipe):
    """Select independently measured, nearby, oppositely directed candidates."""
    if (forward.get("schema") != "fullmag.empty_guide_dispersion_probe.v1"
            or reverse.get("schema") != "fullmag.empty_guide_directional_dispersion.v1"
            or reverse.get("direction") != "negative_x"):
        raise ValueError("Invalid directional dispersion reports")
    if any(r.get("guide_dind_j_m2", 2.8e-3) != recipe.get("guide_dind_j_m2", 2.8e-3)
           for r in (forward, reverse)):
        raise ValueError("Dispersion and series DMI differ")
    selected = []
    for report, direction in ((forward, 1), (reverse, -1)):
        resolution = report.get("frequency_resolution_hz")
        if not isinstance(resolution, (int, float)) or not math.isfinite(resolution) or resolution <= 0:
            raise ValueError("Invalid dispersion frequency resolution")
        if resolution > frequency / 4:
            raise ValueError("Insufficient dispersion frequency resolution")
        candidates = [r for r in report["frequencies"]
                      if r.get("candidate") is True
                      and isinstance(r.get("k_rad_m"), (int, float))
                      and math.isfinite(r["k_rad_m"]) and direction * r["k_rad_m"] > 0
                      and abs(r["k_rad_m"]) <= recipe.get("max_abs_k_rad_m", float("inf"))
                      and abs(r["k_rad_m"]) * recipe.get("probe_spacing_m", 0) < .8*np.pi
                      and isinstance(r.get("group_velocity_estimate_m_s"), (int, float))
                      and math.isfinite(r["group_velocity_estimate_m_s"])
                      and direction * r["group_velocity_estimate_m_s"] > 0
                      and abs(r["frequency_hz"] - frequency) <= resolution / 2]
        if not candidates:
            raise ValueError("No direction-qualified dispersion bin near requested frequency")
        selected.append(min(candidates, key=lambda r: abs(r["frequency_hz"] - frequency)))
    p, m = selected
    if not math.isclose(p["frequency_hz"], m["frequency_hz"], rel_tol=1e-8):
        raise ValueError("Directional dispersion bins differ")
    alpha = [float(r["attenuation_per_m"]) for r in selected]
    if not all(math.isfinite(a) and a >= 0 for a in alpha) or not math.isclose(
            *alpha, rel_tol=0.1, abs_tol=1e-12):
        raise ValueError("Directional attenuation estimates differ")
    return {"k_plus_rad_m": float(p["k_rad_m"]), "k_minus_rad_m": float(m["k_rad_m"]),
            "alpha_per_m": sum(alpha) / 2, "calibration_frequency_hz": float(p["frequency_hz"]),
            "frequency_offset_hz": float(frequency - p["frequency_hz"]),
            "nearby_plus_k_rad_m": [float(r["k_rad_m"]) for r in forward["frequencies"]
                if r.get("candidate") is True and isinstance(r.get("k_rad_m"), (int, float))
                and 0 < r["k_rad_m"] <= recipe.get("max_abs_k_rad_m", float("inf"))
                and abs(r["frequency_hz"] - frequency) <= forward["frequency_resolution_hz"]],
            "nearby_minus_k_rad_m": [float(r["k_rad_m"]) for r in reverse["frequencies"]
                if r.get("candidate") is True and isinstance(r.get("k_rad_m"), (int, float))
                and -recipe.get("max_abs_k_rad_m", float("inf")) <= r["k_rad_m"] < 0
                and abs(r["frequency_hz"] - frequency) <= reverse["frequency_resolution_hz"]]}


def harmonic_phasors(times, signals, frequencies):
    """Joint least-squares cos/sin/offset, using Re[C exp(+i omega t)]."""
    t = np.asarray(times, float)
    y = np.asarray(signals, float)
    f = np.asarray(frequencies, float)
    if (t.ndim != 1 or len(t) < 8 or y.shape[0] != len(t) or f.ndim != 1 or not len(f)
            or not np.all(np.isfinite(t)) or not np.all(np.isfinite(y))
            or not np.all(np.isfinite(f)) or np.any(f <= 0)):
        raise ValueError("Invalid harmonic data")
    dt = np.diff(t)
    if np.any(dt <= 0) or not np.allclose(dt, dt[0], rtol=1e-5, atol=0):
        raise ValueError("Harmonic fit needs a uniform physical clock")
    if np.any(f >= 0.5 / dt[0]) or len(set(f)) != len(f):
        raise ValueError("Frequency exceeds Nyquist or is duplicated")
    if len(f) > 1 and np.min(np.diff(np.sort(f))) * (t[-1] - t[0]) < 2:
        raise ValueError("Requested frequencies are not resolved in this window")
    phase = 2 * np.pi * (t - t[0])[:, None] * f[None, :]
    design = np.column_stack((np.cos(phase), np.sin(phase), np.ones(len(t))))
    flat = y.reshape(len(t), -1)
    coef, _, rank, _ = np.linalg.lstsq(design, flat, rcond=None)
    if rank != design.shape[1] or np.linalg.cond(design) > 50:
        raise ValueError("Ill-conditioned temporal harmonic fit")
    count = len(f)
    c = (coef[:count] - 1j * coef[count:2*count]).reshape((count,) + y.shape[1:])
    residual = np.sqrt(np.mean((flat - design @ coef)**2, axis=0)).reshape(y.shape[1:])
    return c, residual


def directional(positions, phasors, calibration_values, *, max_residual=0.15):
    """Use the project's multi-plane two-wave fit, with a redundant plane."""
    from fullmag.analysis.textures.scattering import WaveguideBranchSpec, decompose_directional_waves
    x = np.asarray(positions, float)
    y = np.asarray(phasors, complex)
    if (x.ndim != 1 or len(x) < 3 or x.shape != y.shape or np.any(np.diff(x) <= 0)
            or not np.all(np.isfinite(x)) or not np.all(np.isfinite(y))):
        raise ValueError("At least three ordered finite probe planes are required")
    c = calibration_values
    if np.any(np.abs(np.diff(x)) * max(abs(c["k_plus_rad_m"]), abs(c["k_minus_rad_m"])) >= .8*np.pi):
        raise ValueError("Spatial alias risk")
    branch = WaveguideBranchSpec("empirical-two-wave", c["k_plus_rad_m"], c["k_minus_rad_m"], c["alpha_per_m"])
    ref = float(np.mean(x))
    result = decompose_directional_waves(x, y, branch, reference_position_m=ref,
                                       max_evanescent_residual_rel=max_residual)
    return {"reference_position_m": ref, "plus": result.forward_flux_amp,
            "minus": result.backward_flux_amp, "condition": result.condition_number,
            "relative_residual": result.relative_residual, "quality": result.quality_code}


def cross_talk_sensitivity(positions, c):
    """Leakage from neighboring measured k bins into the nominal two-wave fit.

    This is model sensitivity, not a statistical uncertainty or a bound on
    unmeasured modes. Test both independent signs of a unit incident wave.
    """
    x = np.asarray(positions, float)
    dx = x - np.mean(x)
    alpha = c["alpha_per_m"]
    plus = c.get("nearby_plus_k_rad_m") or [c["k_plus_rad_m"]]
    minus = c.get("nearby_minus_k_rad_m") or [c["k_minus_rad_m"]]
    leaks = []
    for k in plus:
        d = directional(x, np.exp((-1j*k-alpha)*dx), c)
        leaks.append(abs(d["minus"]) / max(abs(d["plus"]), 1e-30))
    for k in minus:
        d = directional(x, np.exp((-1j*k+alpha)*dx), c)
        leaks.append(abs(d["plus"]) / max(abs(d["minus"]), 1e-30))
    return float(max(leaks))


def recorded_drive_at_probes(stream, guide, settings, geometry, times):
    """Read H_drive on every interpolation stencil, for all recorded frames.

    An absent drive field is not evidence of zero drive. This reader is limited
    to the same FDM layout and object selection as read_waveguide_sections.
    """
    import zarr
    from fullmag.analysis.textures.waveguide_sources import _section_geometry
    from fullmag.analysis.textures.sources import _native_layout, _select_native_fdm
    from fullmag.init.zarr_layouts import attrs_to_dict
    source = stream.source
    if not source.dataset_id or not source.dataset_id.endswith("/m"):
        raise ValueError("An explicit native magnetization dataset is required")
    root = zarr.open_group(str(source.path), mode="r")
    m = root[source.dataset_id]
    name = source.dataset_id.rsplit("/", 1)[0] + "/H_drive"
    if name not in root:
        raise ValueError("Recorded H_drive is required for driven cases")
    drive = root[name]
    if drive.shape != m.shape or drive.shape[0] != len(times) or len(drive.shape) != 2:
        raise ValueError("H_drive does not share the magnetization clock and layout")
    nx, ny, nz = geometry["grid_shape"]
    dx, dy, _ = geometry["spacing_m"]
    ox, oy, _ = geometry["origin_m"]
    layer = geometry["layer_index"]
    attrs = attrs_to_dict(getattr(m, "attrs", {}))
    drive_attrs = attrs_to_dict(getattr(drive, "attrs", {}))
    drive_times = np.asarray(drive_attrs.get("time_s", []), float)
    if drive_times.shape != np.shape(times) or not np.allclose(drive_times, times, rtol=0, atol=1e-18):
        raise ValueError("H_drive physical timestamps differ from magnetization")
    root_attrs = attrs_to_dict(getattr(root, "attrs", {}))
    native_layout = _native_layout(attrs if "stages" in source.dataset_id.split("/")
                                   else {**root_attrs, **attrs})
    offset = 0
    if native_layout is not None:
        native = _select_native_fdm(native_layout, requested_object=stream.support.object_id,
            supplied_mask=None, supplied_periodic=tuple(stream.support.periodic_axes),
            plane="xy", orientation_sign=1, total_values=m.shape[1]//3)
        offset = native.offset * 3
        if native.count != nx*ny*nz:
            raise ValueError("Native object size differs from the measured grid")
    elif m.shape[1] != nx*ny*nz*3:
        raise ValueError("Unsupported H_drive grid layout")
    count = settings["transverse_samples"]
    transverse = ((np.arange(count)+.5)/count-.5)*guide.width_m
    positions = np.r_[settings["left_s_m"], settings["right_s_m"]]
    xy = _section_geometry(guide, positions, transverse)
    xi = (xy[..., 0]-ox)/dx-.5
    yi = (xy[..., 1]-oy)/dy-.5
    if np.any(xi < -1e-9) or np.any(xi > nx-1+1e-9) or np.any(yi < -1e-9) or np.any(yi > ny-1+1e-9):
        raise ValueError("Drive stencil lies outside the measured grid")
    xi, yi = np.clip(xi, 0, nx-1), np.clip(yi, 0, ny-1)
    xi = np.where(np.abs(xi-np.rint(xi)) < 1e-9, np.rint(xi), xi)
    yi = np.where(np.abs(yi-np.rint(yi)) < 1e-9, np.rint(yi), yi)
    peaks = []
    for side in (slice(0, len(settings["left_s_m"])), slice(len(settings["left_s_m"]), None)):
        columns = np.unique(np.concatenate([
            (offset + ((layer*ny + iy.astype(int))*nx + ix.astype(int))*3 + c).ravel()
            for ix in (np.floor(xi[side]), np.ceil(xi[side]))
            for iy in (np.floor(yi[side]), np.ceil(yi[side]))
            for c in range(3)]))
        values = np.asarray(drive.oindex[:, columns])
        if not np.all(np.isfinite(values)):
            raise ValueError("Nonfinite recorded H_drive")
        peaks.append(float(np.max(np.abs(values))))
    return peaks


def clearance(positions, times, summary, start, stop, margin):
    """Check all measured core contours over the window; no extrapolation."""
    try:
        t, s, r = (np.asarray(summary[k], float) for k in ("times_s", "s_m", "radii_m"))
        amb = np.asarray(summary["projection_ambiguous"])
        q = np.asarray(summary["charges_q"], float)
        if (t.shape != times.shape or s.shape != t.shape or r.shape != t.shape
                or q.shape != t.shape or amb.shape != t.shape or not summary.get("selected_track_id")
                or not np.allclose(t, times, rtol=0, atol=max(np.min(np.diff(times))*1e-6, 1e-24))
                or not all(np.all(np.isfinite(a)) for a in (s, r, q))
                or np.any(r <= 0) or amb.dtype.kind != "b" or np.any(amb) or np.any(np.abs(q) < .5)
                or np.any(np.abs(q) > 1.5) or np.any(q*q[0] <= 0)):
            return None, "incomplete_or_ambiguous_core_track"
        gap = np.abs(np.asarray(positions)[:, None] - s[None, start:stop]) - r[None, start:stop]
        distance = float(np.min(gap))
        # The project contract excludes |s - s_core| <= 2 r_eq.
        safe = bool(np.all(gap > r[None, start:stop]) and np.all(gap >= margin))
        return distance, None if safe else "probe_too_close_to_core"
    except (KeyError, ValueError, TypeError):
        return None, "missing_core_track"


def serial_complex(z):
    return {"real": float(z.real), "imag": float(z.imag), "amplitude": float(abs(z)),
            "phase_rad": float(np.angle(z)) if abs(z) > 0 else None}


def analyze(times, positions, fields, summaries, calibrations, *, window_samples, floor=1e-10,
            margin=8e-9, max_residual=.15, max_background=.1, max_cross_talk=.15, drive_peaks=None):
    """Compare field amplitudes only in windows satisfying the stated checks."""
    t = np.asarray(times, float)
    x = np.asarray(positions, float)
    labels = ("w0", "w1", "w1_reverse", "w1_trap", "w2", "w3", "w4", "w5")
    if (set(fields) != set(labels) or x.ndim != 1 or len(x) < 6 or len(x) % 2
            or any(np.shape(fields[k]) != (len(t), len(x)) for k in labels)
            or not all(np.all(np.isfinite(fields[k])) for k in labels)
            or window_samples < 8 or window_samples > len(t)-1 or floor <= 0 or margin < 0
            or not 0 < max_residual < 1 or not 0 < max_background < 1 or not 0 < max_cross_talk < 1):
        raise ValueError("Invalid series, window or quality thresholds")
    if not np.all(np.isfinite(t)) or np.any(np.diff(t) <= 0):
        raise ValueError("Invalid physical clock")
    half = len(x)//2
    sides = {"left": slice(0, half), "right": slice(half, len(x))}
    freqs = list(calibrations)
    windows = []
    # Exclude the equilibrium frame and do not overlap windows.
    for start in range(1, len(t)-window_samples+1, window_samples):
        stop = start + window_samples
        raw = {k: np.asarray(fields[k])[start:stop] for k in labels}
        diffs = {"incident_plus": raw["w1"]-raw["w0"],
                 "incident_minus": raw["w1_reverse"]-raw["w0"],
                 "pinned_empty_incident": raw["w1_trap"]-raw["w0"],
                 "w4_minus_w2": raw["w4"]-raw["w2"],
                 "w3_minus_w1_trap": raw["w3"]-raw["w1_trap"],
                 "w5_minus_w2": raw["w5"]-raw["w2"],
                 "w4_minus_w3": raw["w4"]-raw["w3"],
                 "w4_minus_w5": raw["w4"]-raw["w5"],
                 "w3_minus_w0": raw["w3"]-raw["w0"],
                 "factorial_w4_w2_w3_w1trap": raw["w4"]-raw["w2"]-raw["w3"]+raw["w1_trap"]}
        names = list(diffs)
        data = np.stack([diffs[k] for k in names], axis=1)
        ph, temporal_residual = harmonic_phasors(t[start:stop], data, freqs)
        by_label = {k: ph[:, i, :] for i, k in enumerate(names)}
        if min(freqs) * (t[stop-1]-t[start]) < 4:
            raise ValueError("Fewer than four periods in a window")
        w = {"first_time_s": float(t[start]), "last_time_s": float(t[stop-1]), "bands": []}
        windows.append(w)
        for fi, freq in enumerate(freqs):
            band = {"frequency_hz": float(freq), "sides": {}, "comparisons": {}, "rejections": []}
            w["bands"].append(band)
            measured = {}
            for side, sl in sides.items():
                leakage = cross_talk_sensitivity(x[sl], calibrations[freq])
                side_result = {"fields": {}, "core_clearance_m": {}, "rejections": [],
                               "neighbor_bin_cross_talk_ratio": leakage}
                if leakage > max_cross_talk:
                    side_result["rejections"].append("neighbor_bin_cross_talk_exceeded")
                band["sides"][side] = side_result
                side_index = 0 if side == "left" else 1
                side_result["recorded_H_drive_max_abs"] = {}
                for case in ("w1", "w1_reverse", "w1_trap", "w3", "w4", "w5"):
                    peaks = (drive_peaks or {}).get(case)
                    peak = None if peaks is None or len(peaks) != 2 else peaks[side_index]
                    side_result["recorded_H_drive_max_abs"][case] = peak
                    if peak is None or not math.isfinite(peak) or peak != 0:
                        side_result["rejections"].append(case + ":missing_or_nonzero_recorded_drive")
                for case in ("w2", "w3", "w4", "w5"):
                    dist, why = clearance(x[sl], t, summaries.get(case, {}), start, stop, margin)
                    side_result["core_clearance_m"][case] = dist
                    if why:
                        side_result["rejections"].append(case + ":" + why)
                for name, values in by_label.items():
                    d = directional(x[sl], values[fi, sl], calibrations[freq], max_residual=max_residual)
                    measured[(side, name)] = d
                    side_result["fields"][name] = {
                        "plus": serial_complex(d["plus"]), "minus": serial_complex(d["minus"]),
                        "reference_position_m": d["reference_position_m"], "condition": d["condition"],
                        "relative_residual": d["relative_residual"], "quality": d["quality"]}
                # Compare fitted harmonic RMS to residual RMS on the same
                # differential field and side. This is a quality screen.
                side_result["temporal_quality"] = {}
                for i, name in enumerate(names):
                    harmonic_rms = float(np.sqrt(np.mean(np.abs(by_label[name][fi, sl])**2)/2))
                    residual_rms = float(np.sqrt(np.mean(temporal_residual[i, sl]**2)))
                    qualified = harmonic_rms > floor and residual_rms <= harmonic_rms
                    side_result["temporal_quality"][name] = {
                        "harmonic_rms_sqrt_m": harmonic_rms, "residual_rms_sqrt_m": residual_rms,
                        "qualified": qualified}
                for name in ("incident_plus", "incident_minus", "w4_minus_w2", "w5_minus_w2", "w3_minus_w0", "pinned_empty_incident"):
                    if not side_result["temporal_quality"][name]["qualified"]:
                        side_result["rejections"].append(name + ":unqualified_temporal_fit")
                # Empty-guide counter-wave ratios include reflections and model error.
                for name, main, other in (("incident_plus", "plus", "minus"),
                                          ("incident_minus", "minus", "plus"),
                                          ("pinned_empty_incident", "plus", "minus")):
                    d = measured[(side, name)]
                    a = abs(d[main])
                    ratio = abs(d[other])/a if a > floor else None
                    side_result[name + "_counterwave_ratio"] = ratio
                    if d["quality"] != "ok" or ratio is None or ratio > max_background:
                        side_result["rejections"].append(name + ":unqualified_empty_control")
            # A common conservative gate for comparisons spanning both sides.
            reasons = [side + ":" + why for side in sides for why in band["sides"][side]["rejections"]]
            for side in sides:
                for name in diffs:
                    d = measured[(side, name)]
                    if d["quality"] != "ok":
                        reasons.append(side + ":" + name + ":" + d["quality"])
            band["diagnostic_rejections"] = reasons
            # Gate each direction independently so an unrelated failed reverse
            # control does not suppress a valid forward-only comparison.
            band["comparison_rejections"] = {}
            groups = {
                "w4": (("w4_minus_w2", "incident_plus"), ("w2", "w4"), ("w4", "w1"), "incident_plus"),
                "w5": (("w5_minus_w2", "incident_minus"), ("w2", "w5"), ("w5", "w1_reverse"), "incident_minus"),
                "w3": (("w3_minus_w0", "pinned_empty_incident"), ("w3",), ("w3", "w1_trap"), "pinned_empty_incident")}
            for group, (needed, cores, drives, control) in groups.items():
                failures = []
                for side in sides:
                    sr = band["sides"][side]
                    if sr["neighbor_bin_cross_talk_ratio"] > max_cross_talk:
                        failures.append(side + ":neighbor_bin_cross_talk_exceeded")
                    for case in cores:
                        _, why = clearance(x[sides[side]], t, summaries.get(case, {}), start, stop, margin)
                        if why:
                            failures.append(side + ":" + case + ":" + why)
                    for case in drives:
                        peak = sr["recorded_H_drive_max_abs"][case]
                        if peak is None or not math.isfinite(peak) or peak != 0:
                            failures.append(side + ":" + case + ":missing_or_nonzero_recorded_drive")
                    for name in needed:
                        if not sr["temporal_quality"][name]["qualified"]:
                            failures.append(side + ":" + name + ":unqualified_temporal_fit")
                        if measured[(side, name)]["quality"] != "ok":
                            failures.append(side + ":" + name + ":" + measured[(side, name)]["quality"])
                    ratio = sr[control + "_counterwave_ratio"]
                    if ratio is None or ratio > max_background:
                        failures.append(side + ":" + control + ":unqualified_empty_control")
                band["comparison_rejections"][group] = failures
                if failures:
                    continue
                case, control = needed
                direction = "minus" if group == "w5" else "plus"
                entrance, exit_side = ("right", "left") if group == "w5" else ("left", "right")
                other = "plus" if direction == "minus" else "minus"
                denom = measured[(entrance, control)][direction]
                transmitted = measured[(exit_side, case)][direction]
                reference_out = measured[(exit_side, control)][direction]
                reflected = measured[(entrance, case)][other] - measured[(entrance, control)][other]
                band["comparisons"][case + "_directional_field_ratios"] = {
                    "transmitted_over_empty_same_plane": serial_complex(transmitted/reference_out)
                        if min(abs(reference_out), abs(transmitted)) > floor else None,
                    "excess_counterwave_over_incident": serial_complex(reflected/denom)
                        if abs(denom) > floor and abs(reflected) > floor else None}
            for first, second, names_to_compare in (
                    ("w4", "w3", ("w4_minus_w3", "factorial_w4_w2_w3_w1trap")),
                    ("w4", "w5", ("w4_minus_w5",))):
                failures = (band["comparison_rejections"][first] + band["comparison_rejections"][second])
                for side in sides:
                    for name in names_to_compare:
                        if measured[(side, name)]["quality"] != "ok":
                            failures.append(side + ":" + name + ":" + measured[(side, name)]["quality"])
                band["comparison_rejections"][first + "_vs_" + second] = failures
                if failures:
                    continue
                for side in sides:
                    for name in names_to_compare:
                        band["comparisons"][name + "_" + side] = {
                            direction: serial_complex(measured[(side, name)][direction])
                                if (abs(measured[(side, name)][direction]) > floor and
                                    band["sides"][side]["temporal_quality"][name]["qualified"]) else None
                            for direction in ("plus", "minus")}
                    if second == "w3":
                        for direction in ("plus", "minus"):
                            a = measured[(side, "w4_minus_w2")][direction]
                            b = measured[(side, "w3_minus_w0")][direction]
                            band["comparisons"]["w4_vs_pinned_w3_" + side + "_" + direction] = (
                                serial_complex(a/b) if min(abs(a), abs(b)) > floor else None)
            band["rejections"] = [] if band["comparisons"] else reasons

    return {"schema": "fullmag.waveguide_port_diagnostics.v1", "windows": windows,
            "thresholds": {"floor_sqrt_m": floor, "core_margin_m": margin,
                           "max_spatial_relative_residual": max_residual,
                           "max_empty_counterwave_ratio": max_background, "max_neighbor_bin_cross_talk": max_cross_talk},
            "limitations": ["Field amplitudes only; no flux normalization or force attribution.",
                "Counter-wave ratios in empty controls include physical reflections and fit error.",
                "The empirical two-wave model may omit transverse and evanescent modes.",
                "W4 versus W3 also changes pinning; W5 reverses the drive.",
                "Additional bands require independent bidirectional dispersion calibration."]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("series-dir", "server-results-dir", "forward-dispersion", "reverse-dispersion", "directional-bound", "output"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--frequency-hz", action="append", type=float)
    parser.add_argument("--window-samples", type=int, default=200)
    parser.add_argument("--core-margin-m", type=float, default=8e-9)
    args = parser.parse_args()
    if args.output.exists():
        parser.error("Use a new output file")
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from verify_magnetic_waveguide_series import validate_requests, fingerprint
    from prepare_magnetic_waveguide_smoke import verify_dispersion_evidence, validate_recipe, recipe_sha256
    from fullmag.analysis.textures import open_texture_source
    from fullmag.analysis.textures.transport import StraightWaveguide
    from fullmag.analysis.textures.waveguide_sources import read_waveguide_sections
    series = json.loads((args.series_dir / "waveguide-series.json").read_text())
    requests_path = args.series_dir / "analysis-requests.resolved.json"
    document = json.loads(requests_path.read_text())
    if (series.get("schema") != "fullmag.waveguide_series_qualification.v1"
            or series.get("status") != "measurement_gates_passed"
            or not series.get("measurement_gates") or not all(series["measurement_gates"].values())
            or sha(requests_path) != series["requests_sha256"]):
        raise ValueError("Series qualification or request identity failed")
    recipe = validate_recipe(document["recipe"])
    if recipe_sha256(recipe) != series["qualification_recipe_sha256"]:
        raise ValueError("Recipe differs from series")
    verify_dispersion_evidence(recipe, args.forward_dispersion)
    fwd = json.loads(args.forward_dispersion.read_text())
    rev = json.loads(args.reverse_dispersion.read_text())
    bound = json.loads(args.directional_bound.read_text())
    if (bound.get("schema") != "fullmag.waveguide_directional_bound.v1"
            or bound.get("bound_supported_for_both_directions") is not True
            or bound.get("qualification_recipe_sha256") != recipe_sha256(recipe)
            or bound.get("forward_report_sha256") != sha(args.forward_dispersion)
            or bound.get("reverse_report_sha256") != sha(args.reverse_dispersion)):
        raise ValueError("Directional calibration evidence does not match the recipe and reports")
    freqs = args.frequency_hz or [recipe["drive_frequency_hz"]]
    if recipe["drive_frequency_hz"] not in freqs:
        parser.error("Include the series carrier frequency")
    calibrations = {f: calibration(fwd, rev, f, recipe) for f in freqs}
    requests, sources = validate_requests(document, args.server_results_dir, args.series_dir)
    request = next(iter(requests.values()))
    g = request["parameters"]["waveguide"]
    guide = StraightWaveguide(tuple(g["origin_m"]), tuple(g["direction"]), g["length_m"], g["width_m"])
    base = request["parameters"]["waveguide_probes"]
    spacing = recipe["probe_spacing_m"]
    # Add a fourth plane on each side so the spatial residual is testable.
    left = list(base["left_s_m"])
    right = list(base["right_s_m"])
    left.append(left[-1] + spacing)
    right.insert(0, right[0] - spacing)
    settings = {**base, "left_s_m": left, "right_s_m": right}
    fields, drive_peaks, times, geometry = {}, {}, None, None
    for name, source in sources.items():
        evidence = series["sources"][name]
        if source["api"]["path"] != evidence["path"] or fingerprint(source["local"]) != evidence["local_sha256"]:
            raise ValueError(name + ": source identity mismatch")
        stream = open_texture_source(source["local"], stage_id="propagate",
                                     dataset=source["api"].get("dataset_id"), object_id="waveguide", plane="xy")
        sections = read_waveguide_sections(stream.source, stream.support, guide, settings)
        tt = sections["times_s"]
        if geometry is None:
            geometry = sections["geometry"]
        elif geometry != sections["geometry"]:
            raise ValueError("Source geometries differ")
        if times is None:
            times = tt
        elif times.shape != tt.shape or not np.allclose(times, tt, rtol=0, atol=1e-18):
            raise ValueError("Source clocks differ")
        if name in ("w1", "w1_reverse", "w1_trap", "w3", "w4", "w5"):
            drive_peaks[name] = recorded_drive_at_probes(stream, guide, settings, sections["geometry"], tt)
        fields[name] = np.concatenate((sections["left_branch_signals"][..., 0],
                                       sections["right_branch_signals"][..., 0]), axis=1)
    if (not np.allclose(np.diff(times), recipe["sample_period_s"], rtol=1e-5, atol=0)
            or not math.isclose(float(times[-1]-times[0]), recipe["duration_s"], rel_tol=1e-5)):
        raise ValueError("Field clock differs from recipe")
    jobs = series["jobs"]
    summaries = {"w2": series["texture_track_jobs"]["w2"]["manifest"]["summary"]}
    summaries.update({k: jobs[k + "_vs_" + ("w1_trap" if k == "w3" else "w2")]["manifest"]["summary"]
                      for k in ("w3", "w4", "w5")})
    result = analyze(times, np.r_[left, right], fields, summaries, calibrations,
                     window_samples=args.window_samples, margin=args.core_margin_m, drive_peaks=drive_peaks)
    if any(fingerprint(source["local"]) != series["sources"][name]["local_sha256"]
           for name, source in sources.items()):
        raise ValueError("A source changed during measurement")
    result["provenance"] = {"series_sha256": sha(args.series_dir / "waveguide-series.json"),
        "requests_sha256": sha(requests_path), "forward_dispersion_sha256": sha(args.forward_dispersion),
        "reverse_dispersion_sha256": sha(args.reverse_dispersion),
        "directional_bound_sha256": sha(args.directional_bound),
        "source_sha256": {k: v["local_sha256"] for k, v in series["sources"].items()},
        "positions_m": left+right, "calibrations": calibrations,
        "phasor_convention": "Re[C exp(+i omega t)] with per-window time origin"}
    args.output.write_text(json.dumps(result, indent=2, allow_nan=False) + "\n")
    print(args.output)


if __name__ == "__main__":
    main()
