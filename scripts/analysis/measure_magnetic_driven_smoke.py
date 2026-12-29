#!/usr/bin/env python3
"""Measure a diagnostic in-plane susceptibility from three managed GPU runs.

The output is conditional on the recorded input field, common initial state,
clock, drift and finite-window checks. It is not a converged material spectrum.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re

import numpy as np

from prepare_magnetic_driven_smoke import AMPLITUDES_MT, AMPLITUDE_B_T, CASES, DMI_INPUTS, MS_A_PER_M, render
from prepare_magnetic_waveguide_smoke import read_activation
from verify_magnetic_texture_modes import store_sha256
from fullmag.analysis.textures.sources import _unpack_fdm_mask

BAND_HZ = (3e9, 20e9)


def resolve_store(local_root, server_root, models, activations, label, *, amplitude_b_mt=1.0):
    script = (models / (label + ".py")).read_bytes()
    strengths = [d for d in DMI_INPUTS if script == render(label, server_root, dmi_mj_m2=d, amplitude_b_mt=amplitude_b_mt).encode()]
    if len(strengths) != 1:
        raise ValueError(f"{label}: script differs from the authored model")
    receipt = read_activation(activations, label)
    if hashlib.sha256(script).hexdigest() != receipt["source_sha256"]:
        raise ValueError(f"{label}: activation script hash differs")
    root = local_root / (label + ".zarr") / receipt["run_id"]
    matches = []
    for attempt in sorted(root.glob("*-attempt-*")):
        index = re.fullmatch(r"[A-Za-z0-9_-]+-attempt-([1-9][0-9]*)", attempt.name)
        if not index:
            continue
        paths = [attempt / n for n in ("run.json", "fullmag-run.json", "output-storage.json")]
        if not all(p.is_file() for p in paths):
            continue
        run, done, storage = [json.loads(p.read_text(encoding="utf-8")) for p in paths]
        resolved = run.get("resolved_output_storage") or {}
        saved = storage.get("resolved") or {}
        expected = receipt["run_id"] + "-" + index.group(1)
        if (resolved.get("run_id") != expected or saved.get("run_id") != expected
                or done.get("run_id") != expected or done.get("status") != "completed"
                or storage.get("state") != "succeeded"
                or resolved.get("output_dir") != saved.get("output_dir")
                or saved.get("output_dir") != str(server_root / (label + ".zarr") / receipt["run_id"] / attempt.name)):
            continue
        main = attempt / "main.zarr"
        manifests = list((main / "stages").glob("stage_*_response/manifest.json"))
        if len(manifests) != 1:
            continue
        manifest = json.loads(manifests[0].read_text(encoding="utf-8"))
        provenance = manifest.get("provenance") or {}
        if (manifest.get("stage_id") != "response" or manifest.get("complete") is not True
                or provenance.get("problem_name") != "magnetic_texture_driven_smoke_" + label
                or provenance.get("execution_engine") not in ("cuda_fdm", "fdm_cuda")
                or provenance.get("lossy_fallback_used") is not False):
            continue
        if provenance.get("source_hash") not in (None, receipt["source_sha256"]):
            continue
        matches.append((main, manifests[0].parent, expected))
    if len(matches) != 1:
        raise ValueError(f"{label}: expected one completed strict GPU response for the activated run, found {len(matches)}")
    main, stage, run_id = matches[0]
    return main, stage, {"activation": receipt, "output_run_id": run_id,
                         "Dind_J_per_m2": strengths[0] * 1e-3,
                         "drive_amplitude_B_T": None if label == "control" else amplitude_b_mt * 1e-3,
                         "store_sha256": store_sha256(main)}


def field_series(group, quantity, unit, expected_layout=None):
    """Decode full-grid FDM samples according to their explicit component layout."""
    attrs = dict(group.attrs)
    if (attrs.get("quantity") != quantity or attrs.get("unit") != unit
            or attrs.get("storage_layout") not in ("soa_component_major", "aos_interleaved")
            or attrs.get("component_count") != 3 or attrs.get("component_order") != "xyz"
            or attrs.get("dimension_order") != ["sample", "value"] or attrs.get("scope") != "full"):
        raise ValueError(f"{quantity}: unsupported field metadata")
    layout = (attrs.get("provenance") or {}).get("layout") or {}
    if (layout.get("backend") != "fdm" or layout.get("grid_cells") != [32, 32, 1]
            or layout.get("magnetic_object_id") != "film" or layout.get("object_ids") != ["film"]
            or not layout.get("grid_fingerprint")):
        raise ValueError(f"{quantity}: field does not identify the expected FDM film")
    if "active_mask_lsb0" not in layout:
        raise ValueError(f"{quantity}: missing active-cell mask")
    packed = layout["active_mask_lsb0"]
    # A null mask explicitly denotes an unmasked, fully magnetic FDM box.
    # An absent mask has no such meaning and must not be inferred.
    if packed is not None:
        bits = _unpack_fdm_mask(packed, 1024)
        if not np.all(bits):
            raise ValueError(f"{quantity}: incomplete magnetic support")
    if expected_layout is not None and layout != expected_layout:
        raise ValueError(f"{quantity}: field geometry differs")
    if len(group.shape) != 2 or group.shape[1] != 3 * 1024 or not 8 <= group.shape[0] <= 4096:
        raise ValueError(f"{quantity}: unsupported field shape {group.shape}")
    t = np.asarray(attrs.get("time_s"), dtype=float)
    if t.shape != (group.shape[0],) or not np.all(np.isfinite(t)):
        raise ValueError(f"{quantity}: missing or non-finite physical clock")
    rows = np.asarray(group[:], dtype=float)
    if attrs["storage_layout"] == "aos_interleaved":
        values = rows.reshape(len(t), 1024, 3)
    else:
        values = rows.reshape(len(t), 3, 1024).transpose(0, 2, 1)
    if not np.all(np.isfinite(values)):
        raise ValueError(f"{quantity}: missing or non-finite recorded samples")
    return t, values, layout


def load_case(main, stage, label):
    import zarr
    group = zarr.open_group(str(main), mode="r")
    prefix = stage.relative_to(main).as_posix()
    t, m, layout = field_series(group[prefix + "/fields/m"], "m", "dimensionless")
    h = None
    if label != "control":
        th, h, _ = field_series(group[prefix + "/fields/H_drive"], "H_drive", "A/m", layout)
        if not np.array_equal(t, th):
            raise ValueError(f"{label}: H_drive and magnetization clocks differ")
    # Some writers append the final accepted state twice. Remove it only
    # when the actual vector fields agree at the duplicate time.
    dt = float(np.median(np.diff(t)))
    if dt <= 0 or np.any(np.diff(t) < 0):
        raise ValueError(f"{label}: invalid physical clock")
    keep = [0]
    for i in range(1, len(t)):
        if t[i] - t[keep[-1]] < dt * 1e-6:
            if (not np.allclose(m[i], m[keep[-1]], rtol=1e-10, atol=1e-12)
                    or (h is not None and not np.allclose(h[i], h[keep[-1]], rtol=1e-10, atol=1e-12))):
                raise ValueError(f"{label}: conflicting duplicate frame")
        else:
            keep.append(i)
    t, m = t[keep], m[keep]
    h = None if h is None else h[keep]
    if len(t) < 8 or not np.allclose(np.diff(t), np.median(np.diff(t)), rtol=1e-5, atol=1e-20):
        raise ValueError(f"{label}: frequency analysis requires a uniform physical clock")
    return {"times": t, "m": m, "h": h, "layout": layout}


def topology_check(cases):
    """Check Q at three recorded times for each run, on the authored single layer."""
    from fullmag.analysis.topological_modes import compute_equilibrium_texture_invariants

    layout = cases["control"]["layout"]
    origin, spacing = layout.get("origin_m"), layout.get("cell_size")
    if origin is None or spacing is None or len(origin) != 3 or len(spacing) != 3:
        raise ValueError("Missing physical grid coordinates")
    if not np.all(np.isfinite(origin)) or not np.all(np.asarray(spacing) > 0):
        raise ValueError("Invalid physical grid coordinates")
    x = float(origin[0]) + (np.arange(32) + 0.5) * float(spacing[0])
    y = float(origin[1]) + (np.arange(32) + 0.5) * float(spacing[1])
    results = {}
    for label in CASES:
        m = cases[label]["m"]
        records = []
        for i in sorted({0, len(m) // 2, len(m) - 1}):
            inv = compute_equilibrium_texture_invariants(
                m[i].reshape(32, 32, 3), x_coords_m=x, y_coords_m=y)
            records.append({"time_s": float(cases[label]["times"][i]), "Q": inv.Q,
                            "trust": inv.trust, "multi_core_detected": inv.multi_core_detected})
        results[label] = records
    q0 = results["control"][0]["Q"]
    valid = abs(abs(q0) - 1.0) <= 0.25 and all(
        r["trust"] == "Qualified" and not r["multi_core_detected"]
        and r["Q"] * q0 > 0 and abs(abs(r["Q"]) - 1.0) <= 0.25
        for records in results.values() for r in records)
    return {"sampled": results, "qualified_at_sampled_times": bool(valid),
            "limitation": "Three sampled times do not prove continuous topological stability."}


def measure_series(cases, min_input_fraction=0.1, max_initial_error=1e-6, max_control_drift=0.02,
                   max_tail_fraction=0.1, amplitude_b_t=AMPLITUDE_B_T):
    """Estimate M/H with measured independent drive columns and explicit gates."""
    from fullmag.analysis.textures_driven import compute_circular_dichroism_spectrum

    base, x, y = (cases[k] for k in CASES)
    t = np.asarray(base["times"], dtype=float)
    if t.ndim != 1 or len(t) < 8 or np.any(np.diff(t) <= 0):
        raise ValueError("Invalid reference clock")
    dt = float(np.median(np.diff(t)))
    if not np.allclose(np.diff(t), dt, rtol=1e-5, atol=1e-20):
        raise ValueError("Frequency analysis requires a uniform clock")
    if any(not np.array_equal(t, np.asarray(c["times"])) or c["layout"] != base["layout"]
           for c in (x, y)):
        raise ValueError("Runs must share the same recorded clock and grid")
    m0 = np.asarray(base["m"], dtype=float)
    mx, my = np.asarray(x["m"], dtype=float), np.asarray(y["m"], dtype=float)
    if (m0.ndim != 3 or m0.shape[0] != len(t) or m0.shape[-1] != 3 or
            mx.shape != m0.shape or my.shape != m0.shape or
            not all(np.all(np.isfinite(a)) for a in (m0, mx, my))):
        raise ValueError("Invalid magnetization field shapes or values")
    hx, hy = (np.asarray(c["h"], dtype=float) for c in (x, y))
    if any(h.shape != m0.shape or not np.all(np.isfinite(h)) for h in (hx, hy)):
        raise ValueError("Both runs require finite measured H_drive fields")
    initial_error = max(float(np.max(np.abs(m[0] - m0[0]))) for m in (mx, my))
    drift = float(np.max(np.sqrt(np.mean((m0 - m0[0])**2, axis=(1, 2)))))
    uniform_error = []
    off_axis = []
    for h, axis in ((hx, 0), (hy, 1)):
        mean = h.mean(axis=1)
        peak = float(np.max(np.abs(h)))
        if peak <= 0:
            raise ValueError("A driven run has no measured H_drive")
        uniform_error.append(float(np.max(np.abs(h - mean[:, None, :]))) / peak)
        off_axis.append(float(np.max(np.abs(np.delete(mean, axis, axis=1)))) / peak)
    if max(uniform_error + off_axis) > 1e-5:
        raise ValueError("Drive is not spatially uniform and aligned with its declared axis")
    if amplitude_b_t not in tuple(a * 1e-3 for a in AMPLITUDES_MT):
        raise ValueError("Unsupported drive amplitude")
    envelope = np.interp(t - t[0], [0, 1e-11, 2e-11, 3e-11, 4e-11],
                         [0, 0.5, 1, 0.5, 0], left=0, right=0)
    expected_h = envelope * amplitude_b_t / (4e-7 * np.pi)
    waveform_error = [float(np.max(np.abs(h.mean(axis=1)[:, axis] - expected_h)))
                      / float(np.max(expected_h)) for h, axis in ((hx, 0), (hy, 1))]
    if max(waveform_error) > 1e-5:
        raise ValueError("Recorded H_drive differs from the authored pulse")

    # Global M is in A/m and H_drive is recorded in A/m.
    delta = np.stack([(m - m0).mean(axis=1)[:, :2] * MS_A_PER_M for m in (mx, my)], axis=-1)
    h_mean = np.stack([h.mean(axis=1)[:, :2] for h in (hx, hy)], axis=-1)
    tail_n = max(1, len(t) // 10)
    tail = []
    for i in range(2):
        peak = float(np.max(np.linalg.norm(delta[:, :, i], axis=1)))
        tail.append(float(np.sqrt(np.mean(delta[-tail_n:, :, i]**2)) / peak) if peak > 0 else None)
    if any(v is None for v in tail):
        raise ValueError("A driven run has no measurable mean response")
    freq = np.fft.rfftfreq(len(t), dt)
    m_fft, h_fft = np.fft.rfft(delta, axis=0), np.fft.rfft(h_mean, axis=0)
    band = np.flatnonzero((freq >= BAND_HZ[0]) & (freq <= BAND_HZ[1]))
    if not len(band):
        raise ValueError("No frequency bins in the requested band")
    input_peak = float(max(np.linalg.svd(h_fft[k], compute_uv=False)[0] for k in band))
    rejected, candidates = [], []
    span = float(t[-1] - t[0])
    for k in band:
        sv = np.linalg.svd(h_fft[k], compute_uv=False)
        condition = float(sv[0] / sv[-1]) if sv[-1] > 0 else None
        reasons = []
        if initial_error > max_initial_error:
            reasons.append("initial_states_differ")
        if drift > max_control_drift:
            reasons.append("control_drift")
        if max(tail) > max_tail_fraction:
            reasons.append("response_not_decayed")
        if freq[k] * span < 2:
            reasons.append("fewer_than_two_cycles")
        if input_peak <= 0 or sv[-1] < min_input_fraction * input_peak:
            reasons.append("weak_input")
        if condition is None or condition > 100:
            reasons.append("ill_conditioned_drive_matrix")
        if reasons:
            rejected.append({"frequency_hz": float(freq[k]), "reasons": reasons})
            continue
        chi = np.linalg.solve(h_fft[k].T, m_fft[k].T).T
        cd = compute_circular_dichroism_spectrum(frequencies_hz=[float(freq[k])],
                susceptibility_tensor=chi[None, :, :], phasor_convention="exp_plus_i_omega_t")
        losses = [float(cd.chi_plus_imag_loss[0]), float(cd.chi_minus_imag_loss[0])]
        if not cd.valid_mask[0] or min(losses) < 0 or not np.isfinite(cd.d_cd[0]):
            rejected.append({"frequency_hz": float(freq[k]), "reasons": ["unresolved_or_nonpassive_loss"]})
            continue
        candidates.append({"frequency_hz": float(freq[k]), "drive_condition": condition,
            "minimum_input_relative": float(sv[-1] / input_peak),
            "chi_real": chi.real.tolist(), "chi_imag": chi.imag.tolist(),
            "loss_plus": losses[0], "loss_minus": losses[1], "dichroism": float(cd.d_cd[0])})
    return {"status": "diagnostic_only" if candidates else "no_qualified_frequencies",
            "phasor": "exp_plus_i_omega_t", "susceptibility": "M/H dimensionless SI",
            "frames": len(t), "span_s": span, "dt_s": dt, "dft_bin_hz": 1 / (len(t) * dt),
            "nyquist_hz": 0.5 / dt, "band_hz": list(BAND_HZ),
            "initial_max_abs_error": initial_error, "control_max_rms_drift": drift,
            "drive_uniform_relative_error": uniform_error, "drive_off_axis_relative": off_axis,
            "drive_waveform_relative_error": waveform_error,
            "mean_response_tail_fraction": tail,
            "thresholds": {"min_input_fraction": min_input_fraction, "max_initial_error": max_initial_error,
                           "max_control_drift": max_control_drift, "max_tail_fraction": max_tail_fraction,
                           "max_drive_condition": 100},
            "accepted": candidates, "rejected": rejected,
            "limitations": ["One drive amplitude does not verify linear response.",
                            "Global mean response can hide spatially localized modes.",
                            "Relaxation and finite-window convergence remain unverified.",
                            "No eigenvalue or mode identification is established."]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--models-dir", type=Path, required=True)
    parser.add_argument("--activation-dir", type=Path, required=True)
    parser.add_argument("--local-results-dir", type=Path, required=True)
    parser.add_argument("--server-results-dir", type=Path, required=True)
    parser.add_argument("--amplitude-b-mt", type=float, choices=AMPLITUDES_MT, default=1.0)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.output.exists() or not args.server_results_dir.is_absolute() or ".." in args.server_results_dir.parts:
        parser.error("Use a new output file and an absolute server results root")
    report = {"schema": "fullmag.magnetic_driven_smoke_measurement.v1", "sources": {}, "measurement": None}
    report["drive_amplitude_B_T"] = args.amplitude_b_mt * 1e-3
    try:
        cases = {}
        for label in CASES:
            main_store, stage, identity = resolve_store(args.local_results_dir, args.server_results_dir,
                                                       args.models_dir, args.activation_dir, label,
                                                       amplitude_b_mt=args.amplitude_b_mt)
            report["sources"][label] = identity
            cases[label] = load_case(main_store, stage, label)
        if len({s["Dind_J_per_m2"] for s in report["sources"].values()}) != 1:
            raise ValueError("Control and drive inputs have different DMI")
        report["topology"] = topology_check(cases)
        if not report["topology"]["qualified_at_sampled_times"]:
            report["status"] = "no_qualified_frequencies"
            report["reason"] = "A single skyrmion was not qualified at the sampled times."
        else:
            report["measurement"] = measure_series(cases, amplitude_b_t=args.amplitude_b_mt * 1e-3)
            report["status"] = report["measurement"]["status"]
    except (ValueError, KeyError, OSError, ImportError) as exc:
        report["status"], report["error"] = "not_verified", str(exc)
    with args.output.open("x", encoding="utf-8") as file:
        json.dump(report, file, indent=2, allow_nan=False)
        file.write("\n")
    print(json.dumps({"status": report["status"], "output": str(args.output),
                      "error": report.get("error")}, indent=2))
    return 2 if report["status"] == "not_verified" else (3 if report["status"] == "no_qualified_frequencies" else 0)


if __name__ == "__main__":
    raise SystemExit(main())
