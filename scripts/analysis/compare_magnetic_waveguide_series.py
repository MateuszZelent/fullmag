#!/usr/bin/env python3
"""Compare independently qualified W0–W5 series without running jobs or contacting an API."""
from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import sys

import numpy as np


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def finite(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def digest(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value) is not None


def require(condition, message):
    if not condition:
        raise ValueError(message)


def recipe_common(recipe):
    return {k: v for k, v in recipe.items() if k not in ("drive_frequency_hz", "drive_amplitude_t")}


def runtime_identity(provenance):
    build = provenance.get("build_identity") or {}
    require(digest(build.get("source_snapshot_sha256"))
            and isinstance(build.get("git_commit"), str) and re.fullmatch(r"[0-9a-f]{40}", build["git_commit"]),
            "Missing build source identity")
    keys = ("execution_engine", "execution_mode", "precision", "requested_integrator", "resolved_integrator",
            "demag_operator_kind", "fft_backend", "timestep_policy", "compute_capability", "device_name")
    require(all(provenance.get(k) is not None for k in keys)
            and provenance["execution_engine"] in ("cuda_fdm", "fdm_cuda")
            and provenance["execution_mode"] == "strict" and provenance["precision"] == "double"
            and provenance.get("lossy_fallback_used") is False,
            "Missing or incompatible strict GPU runtime identity")
    return {"source_snapshot_sha256": build["source_snapshot_sha256"], "git_commit": build["git_commit"],
            **{k: provenance[k] for k in keys}}


def model_runtime(models):
    identities = []
    for label, model in models.items():
        prov = model["stage_provenance"]
        require(prov.get("source_hash") == model["script_sha256"], f"{label}: stage script SHA differs")
        identities.append(runtime_identity(prov))
    require(bool(identities) and all(v == identities[0] for v in identities),
            "Runtime differs between model cases")
    return identities[0]


def check_activation(evidence, label):
    a = evidence.get("activation") or {}
    require(a.get("schema") == "fullmag.docker-dev-run-script.v1"
            and a.get("status") == a.get("outcome") == "completed"
            and a.get("state", "terminal") == "terminal" and a.get("exit_code", 0) == 0
            and isinstance(a.get("run_id"), str) and re.fullmatch(r"run-live-[0-9a-f]{64}", a["run_id"])
            and isinstance(a.get("request_id"), str) and bool(a["request_id"])
            and digest(evidence.get("script_sha256"))
            and a.get("source_sha256") == evidence["script_sha256"],
            f"{label}: invalid terminal activation")
    return a["run_id"], a["request_id"]


def check_dispersion(forward_path, reverse_path, recipe, compare):
    require(sha(forward_path) == recipe["dispersion_evidence_sha256"], "Forward dispersion SHA differs")
    forward, reverse = read(forward_path), read(reverse_path)
    for report, labels in ((forward, ("dispersion_pulse", "dispersion_baseline")),
                           (reverse, ("dispersion_reverse_pulse", "dispersion_reverse_baseline"))):
        require(set(report.get("evidence") or {}) == set(labels), "Dispersion lacks paired provenance")
        ids = []
        for label in labels:
            item = report["evidence"][label]
            require(item.get("execution_engine") in ("cuda_fdm", "fdm_cuda")
                    and digest(item.get("stage_manifest_sha256"))
                    and digest(item.get("source_content_hash")) and bool(item.get("source_id")),
                    f"{label}: invalid GPU dispersion provenance")
            ids.append(check_activation(item, label))
        require(len({x[0] for x in ids}) == len({x[1] for x in ids}) == 2, "Dispersion runs were reused")
    dind = recipe.get("guide_dind_j_m2", 2.8e-3)
    require(finite(dind) and dind > 0
            and all(r.get("guide_dind_j_m2", 2.8e-3) == dind for r in (forward, reverse)),
            "Dispersion and recipe interfacial DMI differ")
    fwd_ids = {v["activation"]["run_id"] for v in forward["evidence"].values()}
    rev_ids = {v["activation"]["run_id"] for v in reverse["evidence"].values()}
    require(fwd_ids.isdisjoint(rev_ids), "Directional dispersion runs were reused")
    return compare(forward, reverse, recipe), fwd_ids | rev_ids


def verify_calibration_identity(stream, evidence, store, local_root, recorded_root=None):
    """Match the pinned path and decoded content without reading another archive."""
    current = store.resolve(strict=True)
    root = local_root.resolve(strict=True)
    require(current.is_relative_to(root), "Calibration store outside the selected root")
    if recorded_root is None:
        source_id = stream.source.source_id
        content = stream.source.content_hash
    else:
        require(recorded_root.is_absolute() and ".." not in recorded_root.parts,
                "Invalid original calibration root")
        # Only the common location is replaceable. The validated run, attempt,
        # field, support, times and shape remain part of the proof.
        recorded = recorded_root / current.relative_to(root)
        proof = stream.zarr_location_proof(str(recorded))
        source_id, content = proof["source_id"], proof["content_hash"]
    require(source_id == evidence["source_id"] and content == evidence["source_content_hash"],
            f"{store.parent.name}: calibration source identity differs")


def verify_dispersion_sources(repo, server_root, forward_path, reverse_path, *, recorded_root=None):
    """Check the directional reports against the actual saved GPU fields and scripts."""
    from prepare_magnetic_waveguide_smoke import read_activation, resolve_run
    from prepare_magnetic_waveguide_dispersion import render, template_dind
    from prepare_magnetic_waveguide_reverse_dispersion import render_reverse
    from measure_magnetic_waveguide_dispersion import fit_dispersion, POSITIONS_S_M
    from measure_magnetic_waveguide_reverse_dispersion import reverse_fit, REVERSE_POSITIONS_S_M
    from fullmag.analysis.textures import open_texture_source
    from fullmag.analysis.textures.transport import StraightWaveguide
    from fullmag.analysis.textures.waveguide_sources import read_waveguide_sections

    if recorded_root is not None:
        require(forward_path.parent.parent.resolve() == reverse_path.parent.parent.resolve(),
                "Relocated dispersion reports must share one calibration root")
    templates = forward_path.parent.parent / "waves"
    dind = template_dind(templates)
    identities = {}
    guide = StraightWaveguide((-400e-9, 0), (1, 0), 800e-9, 160e-9)
    for path, labels, renderer, positions, fitter in (
        (forward_path, ("dispersion_pulse", "dispersion_baseline"), render, POSITIONS_S_M, fit_dispersion),
        (reverse_path, ("dispersion_reverse_pulse", "dispersion_reverse_baseline"),
         render_reverse, REVERSE_POSITIONS_S_M, reverse_fit)):
        report = read(path)
        require(report.get("guide_dind_j_m2", 2.8e-3) == dind,
                "Dispersion report and template interfacial DMI differ")
        root = path.parent
        sections = []
        for label in labels:
            evidence = report["evidence"][label]
            script = (root / (label + ".py")).read_bytes()
            expected = renderer(templates, label, server_root / root.name, "gpu").encode()
            activation = read_activation(root / "activations", label)
            require(script == expected and hashlib.sha256(script).hexdigest() == evidence["script_sha256"]
                    and activation == evidence["activation"], f"{label}: script or activation differs")
            store = resolve_run(root / (label + ".zarr"), activation)
            manifests = list((store / "stages").glob("stage_*_propagate/manifest.json"))
            require(len(manifests) == 1 and sha(manifests[0]) == evidence["stage_manifest_sha256"],
                    f"{label}: stage manifest differs")
            stage = read(manifests[0]).get("provenance") or {}
            require(stage.get("execution_engine") in ("cuda_fdm", "fdm_cuda")
                    and stage.get("lossy_fallback_used") is not True
                    and stage.get("problem_name") == "magnetic_textures_waveguide_smoke_" + label,
                    f"{label}: stage is not the expected GPU model")
            require(stage.get("source_hash") == evidence["script_sha256"], f"{label}: stage script SHA differs")
            identities[label] = runtime_identity(stage)
            storage = read(store.parent / "output-storage.json")["resolved"]
            expected_output = server_root / root.name / (label + ".zarr") / store.parent.parent.name / store.parent.name
            require(Path(storage["output_dir"]) == expected_output, f"{label}: output mapping differs")
            stream = open_texture_source(store, stage_id="propagate", object_id="waveguide", plane="xy")
            verify_calibration_identity(stream, evidence, store, root.parent, recorded_root)
            require(stage["execution_engine"] == evidence["execution_engine"],
                    f"{label}: execution engine differs")
            settings = {"left_s_m": positions[:4].tolist(), "right_s_m": positions[4:].tolist(),
                        "transverse_samples": 40, "equilibrium_frame_index": 0, "component": "x",
                        "full_grid_is_waveguide": True}
            sections.append(read_waveguide_sections(stream.source, stream.support, guide, settings))
        a, b = sections
        for key in ("times_s", "left_planes_m", "right_planes_m"):
            require(np.array_equal(a[key], b[key]), f"Dispersion {key} differs between pulse and baseline")
        require(all(a[k] == b[k] for k in ("geometry", "component", "basis")),
                "Dispersion projection differs between pulse and baseline")
        def signal(section):
            return np.concatenate((section["left_branch_signals"][:, :, 0],
                                   section["right_branch_signals"][:, :, 0]), axis=1)
        fit = fitter(a["times_s"], positions, signal(a), signal(b))
        recorded_fit = {k: v for k, v in report.items() if k not in ("evidence", "guide_dind_j_m2")}
        require(same_measurement(fit, recorded_fit), "Recomputed directional dispersion differs")
    for a, b in (("dispersion_pulse", "dispersion_baseline"),
                 ("dispersion_reverse_pulse", "dispersion_reverse_baseline")):
        require(identities[a] == identities[b], "Dispersion pulse and baseline runtimes differ")
    return {"positive_x": identities["dispersion_pulse"], "negative_x": identities["dispersion_reverse_pulse"]}


def phase_gate(measurement, recipe, direction, floor):
    """Check the producer's signed phase pairs rather than accepting a status flag."""
    if not isinstance(measurement, dict) or measurement.get("drive_band_verified") is not True:
        return False
    f = recipe["drive_frequency_hz"]
    if not finite(measurement.get("drive_frequency_hz")) or not math.isclose(
            measurement["drive_frequency_hz"], f, rel_tol=1e-10):
        return False
    levels = measurement.get("drive_band_rms") or []
    fractions = measurement.get("drive_band_power_fraction") or []
    cycles = measurement.get("recorded_drive_cycles")
    if (not finite(floor) or floor <= 0 or not finite(cycles) or cycles < 4
            or len(levels) != 3 or len(fractions) != 3
            or not all(finite(v) and v > floor for v in levels)
            or not all(finite(v) and v >= .5 for v in fractions)):
        return False
    pairs = measurement.get("pairs") or []
    if len(pairs) != 2:
        return False
    positions = ([250e-9 + i * recipe["probe_spacing_m"] for i in range(3)] if direction == 1
                 else [550e-9 - i * recipe["probe_spacing_m"] for i in range(3)])
    for i, p in enumerate(pairs):
        keys = ("from_s_m", "to_s_m", "phase_delay_rad", "phase_uncertainty_rad")
        if not all(finite(p.get(k)) for k in keys):
            return False
        dx = direction * (p["to_s_m"] - p["from_s_m"])
        phase, sigma = p["phase_delay_rad"], p["phase_uncertainty_rad"]
        if (p.get("alias_safe") is not True or p.get("positive_delay") is not True
                or not math.isclose(p["from_s_m"], positions[i], rel_tol=1e-9, abs_tol=1e-18)
                or not math.isclose(p["to_s_m"], positions[i+1], rel_tol=1e-9, abs_tol=1e-18)
                or not math.isclose(dx, recipe["probe_spacing_m"], rel_tol=1e-5, abs_tol=0)
                or sigma < 0 or phase <= max(.1, sigma) or phase + sigma >= .8 * math.pi
                or phase > recipe["max_abs_k_rad_m"] * dx + sigma):
            return False
    return True


def motion_series(report, key):
    summary = report["jobs"][key]["manifest"]["summary"]
    alignment = summary.get("control_alignment") or {}
    t, s, u = (alignment.get(k) for k in
               ("times_s", "net_wave_displacement_s_m", "net_wave_displacement_u_m"))
    if t is None or s is None:
        return None
    t, s = np.asarray(t, dtype=float), np.asarray(s, dtype=float)
    if (t.ndim != 1 or len(t) < 8 or s.shape != t.shape or not np.all(np.isfinite(t))
            or not np.all(np.isfinite(s)) or np.any(np.diff(t) <= 0)):
        return None
    u = None if u is None else np.asarray(u, dtype=float)
    if u is not None and (u.shape != t.shape or not np.all(np.isfinite(u))):
        u = None
    return t, s, u


def window_fit(t, s):
    if len(t) < 4:
        return None
    tau = t - t[0]
    scale = float(tau[-1])
    if scale <= 0:
        return None
    design = np.column_stack((np.ones(len(t)), tau / scale))
    coeff = np.linalg.lstsq(design, s, rcond=None)[0]
    return {"start_s": float(t[0]), "end_s": float(t[-1]), "samples": len(t),
            "slope_m_s": float(coeff[1] / scale),
            "residual_rms_m": float(np.sqrt(np.mean((s - design @ coeff)**2)))}


def motion_metrics(t, s, u):
    mid = len(t) // 2
    first, last = window_fit(t[:mid], s[:mid]), window_fit(t[mid:], s[mid:])
    return {"final_longitudinal_m": float(s[-1]),
            "final_transverse_m": None if u is None else float(u[-1]),
            "max_abs_longitudinal_m": float(np.max(np.abs(s))),
            "first_half": first, "last_half": last,
            "slope_window_difference_m_s": None if first is None or last is None
            else last["slope_m_s"] - first["slope_m_s"],
            "steady_state_verified": False}


def response_metrics(report, recipe):
    measured = report.get("measurements") or {}
    result = {}
    floor = measured.get("signal_floor_sqrt_m")
    for direction, key in (("positive_x", "w4_over_w1"), ("negative_x", "w5_over_w1_reverse")):
        curve = (measured.get("downstream_field_response") or {}).get(key) or {}
        windows = curve.get("windows") or []
        if not finite(floor) or floor <= 0 or len(windows) != 2:
            result[direction] = {"available": False, "reason": "missing_qualified_windows"}
            continue
        require(curve.get("basis") == "exp(+iwt)", f"{key}: unsupported phase convention")
        if not finite(curve.get("frequency_hz")) or not math.isclose(
                curve["frequency_hz"], recipe["drive_frequency_hz"], rel_tol=1e-10):
            raise ValueError(f"{key}: frequency differs from recipe")
        a, b = windows
        if not all(finite(w.get(k)) for w in windows for k in ("first_time_s", "last_time_s")):
            raise ValueError(f"{key}: invalid window clock")
        require(a["last_time_s"] < b["first_time_s"], f"{key}: windows overlap")
        for w in windows:
            n = w.get("sample_count")
            require(type(n) is int and n >= 4
                    and math.isclose(w["last_time_s"] - w["first_time_s"],
                                     (n-1)*recipe["sample_period_s"], rel_tol=1e-5, abs_tol=1e-18)
                    and (w["last_time_s"]-w["first_time_s"])*recipe["drive_frequency_hz"] >= 4,
                    f"{key}: window does not resolve the recipe")
        sa, sb = a.get("sections") or [], b.get("sections") or []
        require(len(sa) == len(sb) and len(sa) > 0, f"{key}: section mismatch")
        sections = []
        for x, y in zip(sa, sb):
            require(finite(x.get("position_m")) and finite(y.get("position_m"))
                    and math.isclose(x["position_m"], y["position_m"], rel_tol=1e-9),
                    f"{key}: section positions differ")
            def qualified(z):
                ks = ("gain", "phase_rad", "texture_rms_sqrt_m", "empty_rms_sqrt_m",
                      "texture_explained", "empty_explained",
                      "texture_residual_rms_sqrt_m", "empty_residual_rms_sqrt_m")
                return (all(finite(z.get(k)) for k in ks) and z["gain"] > 0
                        and min(z["texture_rms_sqrt_m"], z["empty_rms_sqrt_m"]) > floor
                        and min(z["texture_explained"], z["empty_explained"]) >= .5
                        and min(z["texture_residual_rms_sqrt_m"], z["empty_residual_rms_sqrt_m"]) >= 0
                        and math.isclose(z["gain"], z["texture_rms_sqrt_m"] / z["empty_rms_sqrt_m"],
                                         rel_tol=1e-6))
            if not (qualified(x) and qualified(y)):
                sections.append({"position_m": y["position_m"], "available": False, "reason": "weak_or_unresolved"})
                continue
            sections.append({"position_m": y["position_m"], "available": True,
                "gain": y["gain"], "phase_rad": y["phase_rad"],
                "gain_window_difference": y["gain"] - x["gain"],
                "phase_window_difference_rad": math.atan2(math.sin(y["phase_rad"]-x["phase_rad"]),
                                                          math.cos(y["phase_rad"]-x["phase_rad"])),
                "texture_residual_rms_sqrt_m": y["texture_residual_rms_sqrt_m"],
                "empty_residual_rms_sqrt_m": y["empty_residual_rms_sqrt_m"]})
        result[direction] = {"available": any(s["available"] for s in sections), "sections": sections}
    return result


def checked_coverage(report, recipe):
    """Recompute track coverage; legacy reports cannot qualify by setting status flags."""
    from verify_magnetic_waveguide_series import TEXTURE_COVERAGE_SCHEMA, texture_track_coverage
    m = report.get("measurements") or {}
    recorded = m.get("texture_track_coverage") or {}
    require(recorded.get("schema") == TEXTURE_COVERAGE_SCHEMA
            and isinstance((report.get("texture_track_jobs") or {}).get("w2"), dict),
            "Legacy or missing independent W2 texture coverage")
    n, start, end = (m.get(k) for k in ("frame_count", "time_begin_s", "time_end_s"))
    dt = recipe["sample_period_s"]
    require(type(n) is int and 3 <= n <= 1_000_000 and finite(start) and finite(end)
            and finite(dt) and dt > 0 and math.isclose(start + (n-1)*dt, end, rel_tol=1e-9, abs_tol=dt*1e-6),
            "Invalid field clock for texture coverage")
    times = start + np.arange(n) * dt
    summaries = {key: value["manifest"]["summary"] for key, value in (report.get("jobs") or {}).items()}
    w2 = report["texture_track_jobs"]["w2"]["manifest"]["summary"]
    actual = texture_track_coverage(times, summaries, w2, recorded.get("grid_spacing_m"))
    require(same_measurement(actual, recorded), "Recorded texture coverage differs from tracks")
    return actual


def compare_measurements(report, recipe, dispersion):
    m = report.get("measurements") or {}
    coverage = checked_coverage(report, recipe)
    field = m.get("field_diagnostics") or {}
    gates = {name: phase_gate(measurement, recipe, sign, m.get("signal_floor_sqrt_m"))
             for name, measurement, sign in (
        ("incident_positive", m.get("incident_w1_minus_w0"), 1),
        ("incident_negative", m.get("reverse_incident_w1_minus_w0"), -1),
        ("output_negative", field.get("w5_minus_w2_direction"), -1))}
    gates["dispersion_both_directions"] = dispersion["bound_supported_for_both_directions"] is True
    gates["texture_tracks_complete"] = coverage["complete"]
    motion = {"available": False, "reason": "incomplete_or_misaligned_texture_tracks"}
    if coverage["complete"]:
        forward, reverse = motion_series(report, "w4_vs_w2"), motion_series(report, "w5_vs_w2")
        require(forward is not None and reverse is not None, "Missing verified motion alignment")
        tf, sf, uf = forward
        tr, sr, ur = reverse
        aligned = tf.shape == tr.shape and np.allclose(tf, tr, rtol=0, atol=recipe["sample_period_s"]*1e-6)
        above = all(float(np.max(np.abs(x))) > coverage["motion_reference_m"] for x in (sf, sr))
        motion = {"available": True, "positive": motion_metrics(tf, sf, uf), "negative": motion_metrics(tr, sr, ur),
                  "paired_clock_compatible": bool(aligned), "above_reference_both_directions": above,
                  "reference_m": coverage["motion_reference_m"], "reference_is_physical_uncertainty": False}
        if aligned:
            motion.update(even_final_m=float((sf[-1] + sr[-1]) / 2),
                          odd_final_m=float((sf[-1] - sr[-1]) / 2))
            if uf is not None and ur is not None:
                motion.update(even_final_transverse_m=float((uf[-1] + ur[-1]) / 2),
                              odd_final_transverse_m=float((uf[-1] - ur[-1]) / 2))
    if not all(gates.values()):
        return {"direction_gates": gates, "texture_track_coverage": coverage, "motion_observations": motion,
                "qualified_response": None, "reason": "direction_dispersion_or_texture_coverage_unqualified"}
    response = response_metrics(report, recipe)
    mirrored = []
    pos = (response.get("positive_x") or {}).get("sections", [])
    neg = (response.get("negative_x") or {}).get("sections", [])
    for a in pos:
        for b in neg:
            if (a.get("available") and b.get("available")
                    and math.isclose(a["position_m"] + b["position_m"], 800e-9, rel_tol=1e-9)):
                phase = a["phase_rad"] - b["phase_rad"]
                mirrored.append({"positive_position_m": a["position_m"], "negative_position_m": b["position_m"],
                    "gain_positive_minus_negative": a["gain"] - b["gain"],
                    "phase_positive_minus_negative_rad": math.atan2(math.sin(phase), math.cos(phase))})
    return {"direction_gates": gates, "texture_track_coverage": coverage, "motion_observations": motion,
            "qualified_response": response, "mirrored_response_differences": mirrored,
            "positive_output_direction_verified": False}


def same_measurement(actual, recorded):
    if isinstance(actual, dict) and isinstance(recorded, dict):
        return actual.keys() == recorded.keys() and all(same_measurement(actual[k], recorded[k]) for k in actual)
    if isinstance(actual, (list, tuple)) and isinstance(recorded, (list, tuple)):
        return len(actual) == len(recorded) and all(same_measurement(a, b) for a, b in zip(actual, recorded))
    if finite(actual) and finite(recorded):
        return math.isclose(actual, recorded, rel_tol=1e-8, abs_tol=1e-18)
    return type(actual) is type(recorded) and actual == recorded


def verify_archive_source(manifest, digest):
    """The API binds a whole archive. The worker binds one decoded stage and dataset."""
    source = manifest["source"]
    return (source.get("content_sha256") == digest
            and source.get("source_id") == "artifact:" + digest[:16]
            and source.get("stage_id") == "propagate")


def verify_decoded_source(provenance, role, proof):
    return all(provenance.get(role + "_" + suffix) == proof[key]
               for key, suffix in (("source_id", "id"), ("content_hash", "content_hash"),
                                   ("stage_id", "stage_id"), ("dataset_id", "dataset_id")))


def load_verified_series(directory, report_path, requests_path, server_root, tools):
    """Recheck the producer's evidence against actual scripts, receipts and archives."""
    (validate_requests, model_evidence, fingerprint, validate_job_recipe, pairs, validate_recipe,
     recipe_sha256, sections_for, measured_protocol) = tools
    report, request = read(report_path), read(requests_path)
    require(report.get("schema") == "fullmag.waveguide_series_qualification.v1"
            and report.get("status") in ("measurement_gates_passed", "measured_unqualified")
            and report.get("errors") == [] and isinstance(report.get("measurements"), dict),
            f"{directory}: series has no completed measurement report")
    require(report.get("requests_sha256") == sha(requests_path), f"{directory}: request SHA differs")
    from verify_magnetic_waveguide_series import validate_w2_track_job, w2_track_request, validate_field_completeness
    recipe = validate_recipe(request["recipe"])
    require(report.get("qualification_recipe_sha256") == recipe_sha256(recipe), "Recipe SHA differs")
    server = server_root / directory.name
    requests, sources = validate_requests(request, server, directory)
    expected_guide = {"kind": "straight", "origin_m": [-400e-9, 0], "direction": [1, 0],
                      "length_m": 800e-9, "width_m": 160e-9}
    require(all(r["parameters"].get("waveguide") == expected_guide
                and r.get("support") == {"plane": "xy", "slice_mode": "midplane"}
                for r in requests.values()), "Guide or support differs from authored model")
    require(set(sources) == {"w0", "w1", "w1_trap", "w1_reverse", "w2", "w3", "w4", "w5"},
            "Both incident directions and all W0–W5 controls are required")
    models = model_evidence(sources, directory, server, directory, directory / "activations", "gpu", recipe)
    require(report.get("models") == models, f"{directory}: model or stage evidence differs")
    model_runtime(models)
    require(set(report.get("sources") or {}) == set(sources), "Source inventory differs")
    hashes = {}
    for label, src in sources.items():
        h = fingerprint(src["local"])
        hashes[label] = h
        entry = report["sources"][label]
        require(entry.get("path") == src["api"]["path"] and entry.get("local_sha256") == h,
                f"{label}: archive SHA or source path differs")
    # Read each field once and reconstruct the path-dependent identity at
    # the independently checked server mount, not the current WSL location.
    sections, proofs = {}, {}
    for label, src in sources.items():
        sections[label], proofs[label] = sections_for(src, requests["w1_vs_w0"])
    for key, (src, ref, sc, rc, _) in pairs.items():
        result = report["jobs"][key]
        validate_job_recipe(result, requests[key], recipe)
        manifest = result["manifest"]
        require(verify_archive_source(manifest, hashes[src])
                and manifest["completeness"]["is_complete"] is True, f"{key}: incomplete or mismatched source")
        prov = (manifest.get("summary") or {}).get("protocol_provenance") or {}
        require((prov.get("source_case"), prov.get("reference_case")) == (sc, rc),
                f"{key}: protocol case differs")
        identity = report["reference_identity_jobs"].get(ref)
        require(identity is not None, f"{key}: missing reference identity")
        require(verify_archive_source(identity["manifest"], hashes[ref])
                and verify_decoded_source(prov, "reference", proofs[ref])
                and verify_decoded_source(prov, "source", proofs[src]),
                f"{key}: reference or source identity differs")
        if sc in ("W4", "W5"):
            sign = 1 if sc == "W4" else -1
            require(prov.get("incident_drive_direction") == sign
                    and prov.get("incident_port") == ("left" if sign == 1 else "right"),
                    f"{key}: incident direction or port differs")
            incident = prov.get("incident_sources") or {}
            for case, label in (("W1", "w1" if sign == 1 else "w1_reverse"), ("W0", "w0")):
                c = incident.get(case) or {}
                identity_job = (report["jobs"]["w1_vs_w0"] if label == "w1"
                                else report["reference_identity_jobs"][label])
                require(verify_archive_source(identity_job["manifest"], hashes[label])
                        and c.get("fingerprint") == hashes[label]
                        and all(c.get(k) == proofs[label][k] for k in ("source_id", "stage_id", "dataset_id")),
                        f"{key}: {case} incident identity differs")
    track = (report.get("texture_track_jobs") or {}).get("w2")
    require(isinstance(track, dict), "Legacy or missing independent W2 texture coverage")
    validate_w2_track_job(track, w2_track_request(sources, requests),
                          report["reference_identity_jobs"]["w2"], hashes["w2"])
    count = (report["measurements"] or {}).get("frame_count")
    for job in (*report["jobs"].values(), track):
        validate_field_completeness(job["manifest"], count)
    checked_coverage(report, recipe)
    floor = report["measurements"].get("signal_floor_sqrt_m")
    require(finite(floor) and floor > 0, "Invalid recorded signal floor")
    # Read the saved fields again. The reported phase directions alone are not evidence.
    summaries = {key: report["jobs"][key]["manifest"]["summary"] for key in pairs}
    recomputed = measured_protocol(sections, summaries, floor, recipe, track["manifest"]["summary"])
    require(same_measurement(recomputed, report["measurements"]),
            "Recomputed field measurements differ from the report")
    require(all(fingerprint(src["local"]) == hashes[label] for label, src in sources.items()),
            "An archive changed during verification")
    runs, requests_seen = set(), set()
    for label, model in models.items():
        run, request_id = check_activation(model, label)
        require(run not in runs and request_id not in requests_seen, "A series reused an activation")
        runs.add(run)
        requests_seen.add(request_id)
    return recipe, report, runs, requests_seen


def sensitivity(left, right, left_recipe, right_recipe, *, motion_compatible=True):
    """Finite differences only for one changed input, without statistical error bars."""
    changed = [k for k in ("drive_frequency_hz", "drive_amplitude_t")
               if left_recipe.get(k, 1.5e-3) != right_recipe.get(k, 1.5e-3)]
    if len(changed) != 1:
        return None
    key = changed[0]
    delta = right_recipe.get(key, 1.5e-3) - left_recipe.get(key, 1.5e-3)
    out = {"parameter": key, "parameter_delta": delta, "motion": {}, "response": {}}
    if not all(left["direction_gates"].values()) or not all(right["direction_gates"].values()):
        return out
    for direction in ("positive", "negative") if motion_compatible else ():
        l, r = (x["motion_observations"].get(direction) for x in (left, right))
        if (l and r and left["motion_observations"].get("above_reference_both_directions") is True
                and right["motion_observations"].get("above_reference_both_directions") is True):
            diff = r["final_longitudinal_m"] - l["final_longitudinal_m"]
            out["motion"][direction] = {"final_delta_m": diff, "secant_m_per_unit": diff / delta}
            if l["final_transverse_m"] is not None and r["final_transverse_m"] is not None:
                transverse = r["final_transverse_m"] - l["final_transverse_m"]
                out["motion"][direction].update(transverse_delta_m=transverse,
                                               transverse_secant_m_per_unit=transverse / delta)
    for direction in ("positive_x", "negative_x"):
        def sections(item):
            response = item.get("qualified_response") or {}
            return {v["position_m"]: v for v in (response.get(direction) or {}).get("sections", [])
                    if v.get("available")}
        l, r = sections(left), sections(right)
        rows = []
        for pos in sorted(l.keys() & r.keys()):
            g = r[pos]["gain"] - l[pos]["gain"]
            dp = math.atan2(math.sin(r[pos]["phase_rad"] - l[pos]["phase_rad"]),
                            math.cos(r[pos]["phase_rad"] - l[pos]["phase_rad"]))
            rows.append({"position_m": pos, "gain_delta": g, "gain_secant_per_unit": g / delta,
                         "phase_delta_rad_wrapped": dp, "phase_secant_rad_per_unit": dp / delta})
        out["response"][direction] = rows
    return out


def compare_series(entries):
    require(len(entries) == 3, "Exactly three independently run series are required")
    common = recipe_common(entries[0][1])
    runs, reqs, names = set(), set(), set()
    runtime = None
    output = {}
    for name, recipe, report, run_ids, request_ids, dispersion in entries:
        require(name not in names and recipe_common(recipe) == common, "Model or fixed recipe parameters differ")
        actual_runtime = model_runtime(report["models"])
        if runtime is None:
            runtime = actual_runtime
        else:
            require(runtime == actual_runtime, "Series were run on different GPU builds or settings")
        require(not runs.intersection(run_ids) and not reqs.intersection(request_ids), "Series reused an activation")
        names.add(name); runs.update(run_ids); reqs.update(request_ids)
        output[name] = compare_measurements(report, recipe, dispersion)
    # Do not compare final displacements from different physical time grids.
    reference_times, motion_compatible, measurement_clock = None, True, None
    for _, _recipe, report, *_ in entries:
        measured = report.get("measurements") or {}
        clock = tuple(measured.get(k) for k in ("time_begin_s", "time_end_s", "frame_count", "signal_floor_sqrt_m"))
        require(all(finite(v) for v in clock), "Missing measured clock or signal floor")
        if measurement_clock is None:
            measurement_clock = clock
        else:
            require(all(math.isclose(a, b, rel_tol=1e-9, abs_tol=1e-18)
                        for a, b in zip(measurement_clock, clock)), "Measurement clocks or floors differ")
        for key in ("w4_vs_w2", "w5_vs_w2"):
            motion = motion_series(report, key) if checked_coverage(report, _recipe)["complete"] else None
            if motion is not None:
                if reference_times is None:
                    reference_times = motion[0]
                else:
                    if (reference_times.shape != motion[0].shape
                            or not np.allclose(reference_times, motion[0], rtol=1e-9, atol=1e-18)):
                        motion_compatible = False
    differences = {}
    for i, (a, ar, *_) in enumerate(entries):
        for b, br, *_ in entries[i+1:]:
            differences[f"{a}_to_{b}"] = sensitivity(output[a], output[b], ar, br,
                                                     motion_compatible=motion_compatible)
    return {"schema": "fullmag.waveguide_series_comparison.v1", "series": output,
            "series_runtime": runtime, "motion_clocks_compatible": motion_compatible, "parameter_secants": differences,
            "limitations": [
                "Differences compare matched positions and physical windows. They are descriptive secants, not derivatives.",
                "Motion is W4/W5 minus W2 in laboratory coordinates. Direction gates do not establish causal force.",
                "W4 outgoing direction is not independently estimated by the producer report.",
                "Window differences and residual RMS are diagnostics, not confidence intervals. No independent replicates are available.",
                "Frequency and amplitude differences may be nonlinear. Phase secants use wrapped shortest differences.",
                "No flux normalization, energy balance, steady-state or grid/time-step convergence is established.",
                "Dispersion is a finite-window projected phase fit, not a group velocity or a bound on every mode."]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument("--server-results-root", type=Path, required=True,
                        help="Solver-visible parent of the three named series directories")
    parser.add_argument("--series", nargs=3, action="append", metavar=("DIR", "REPORT", "REQUESTS"), required=True,
                        help="Local series directory, completed waveguide-series.json, resolved requests JSON")
    parser.add_argument("--recorded-calibration-root", type=Path,
                        help="Original absolute host directory containing both dispersion directories. "
                             "Used only to verify the identity of relocated fields.")
    parser.add_argument("--forward-dispersion", type=Path, required=True)
    parser.add_argument("--reverse-dispersion", type=Path, required=True)
    parser.add_argument("--reverse-dispersion-sha256", required=True, help="Pinned reverse report SHA-256")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    require(args.server_results_root.is_absolute() and ".." not in args.server_results_root.parts,
            "Invalid solver-visible results root")
    require(not args.output.exists(), "Output must be a new file")
    require(digest(args.reverse_dispersion_sha256) and sha(args.reverse_dispersion) == args.reverse_dispersion_sha256,
            "Reverse dispersion SHA differs")
    sys.path.insert(0, str(args.repo_root / "scripts/analysis"))
    from verify_magnetic_waveguide_series import (
        validate_requests, model_evidence, fingerprint, validate_job_recipe, PAIRS, sections_and_location_proof, measured_protocol)
    from prepare_magnetic_waveguide_smoke import validate_recipe, recipe_sha256, verify_dispersion_evidence
    from measure_magnetic_waveguide_reverse_dispersion import compare_directional_reports
    calibration_runtimes = verify_dispersion_sources(args.repo_root, args.server_results_root,
                                                     args.forward_dispersion, args.reverse_dispersion,
                                                     recorded_root=args.recorded_calibration_root)
    tools = (validate_requests, model_evidence, fingerprint, validate_job_recipe, PAIRS,
             validate_recipe, recipe_sha256, sections_and_location_proof, measured_protocol)
    require(len(args.series) == 3, "Supply three --series arguments")
    entries, evidence = [], {}
    input_hashes = {p: sha(p) for p in (args.forward_dispersion, args.reverse_dispersion)}
    for _, reportname, requestname in args.series:
        for path in (Path(reportname), Path(requestname)):
            input_hashes[path] = sha(path)
    for dirname, reportname, requestname in args.series:
        directory, report_path, requests_path = map(Path, (dirname, reportname, requestname))
        recipe, report, runs, requests_seen = load_verified_series(
            directory, report_path, requests_path, args.server_results_root, tools)
        verify_dispersion_evidence(recipe, args.forward_dispersion)
        dispersion, druns = check_dispersion(args.forward_dispersion, args.reverse_dispersion, recipe,
                                             compare_directional_reports)
        require(not runs.intersection(druns), "Series reused a dispersion run")
        entries.append((directory.name, recipe, report, runs, requests_seen, dispersion))
        evidence[directory.name] = {"report_sha256": sha(report_path), "requests_sha256": sha(requests_path),
                                    "recipe_sha256": recipe_sha256(recipe), "run_ids": sorted(runs),
                                    "source_archive_sha256": {k: v["local_sha256"]
                                                              for k, v in report["sources"].items()}}
    require(all(sha(path) == h for path, h in input_hashes.items()), "An input report changed during verification")
    output = compare_series(entries)
    output["calibration_runtime"] = {
        direction: {"identity": identity, "matches_series": identity == output["series_runtime"]}
        for direction, identity in calibration_runtimes.items()}
    if not all(v["matches_series"] for v in output["calibration_runtime"].values()):
        output["limitations"].append("A directional dispersion calibration used a different runtime; "
                                     "its applicability to the series remains unverified.")
    output["evidence"] = {"series": evidence, "forward_dispersion_sha256": sha(args.forward_dispersion),
                          "reverse_dispersion_sha256": sha(args.reverse_dispersion)}
    output["dispersion"] = {name: dispersion for name, _, _, _, _, dispersion in entries}
    with args.output.open("x", encoding="utf-8") as handle:
        json.dump(output, handle, indent=2, allow_nan=False)
        handle.write("\n")
    print(args.output)


if __name__ == "__main__":
    main()
