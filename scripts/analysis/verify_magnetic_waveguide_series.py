#!/usr/bin/env python3
"""Submit W0–W5 controls to a selected Fullmag API and measure their saved fields.

The local result root must be the host view of the same files visible to the
API. File fingerprints verify that mapping. The report separates observed
signals and motion from unverified force, flux, and equilibrium claims.
"""
from __future__ import annotations

import argparse
import base64
import re
import hashlib
import json
import math
import os
from pathlib import Path
import struct
import time
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlencode
from urllib.request import ProxyHandler, Request, build_opener

import numpy as np

JOBS = "/analysis/textures/jobs"
RESULTS = "/analysis/textures/results/"
DRIVE_FREQUENCY_HZ = 18e9
PAIRS = {
    "w1_vs_w0": ("w1", "w0", "W1", "W0", False),
    "w3_vs_w1_trap": ("w3", "w1_trap", "W3", "W1_trap", True),
    "w4_vs_w2": ("w4", "w2", "W4", "W2", False),
    "w5_vs_w2": ("w5", "w2", "W5", "W2", False),
}


class API:
    def __init__(self, port: int):
        if not 1 <= port <= 65535:
            raise ValueError("Invalid API port")
        self.base = f"http://127.0.0.1:{port}/v2"
        self.opener = build_opener(ProxyHandler({}))
        self.scope = None

    def request(self, path: str, body=None):
        headers = {"Accept": "application/json", "Cache-Control": "no-store"}
        if self.scope:
            headers["x-fullmag-session-scope"] = self.scope
        data = None
        if body is not None:
            data = json.dumps(body, allow_nan=False).encode()
            headers["Content-Type"] = "application/json"
        try:
            with self.opener.open(Request(self.base + path, data=data, headers=headers), timeout=30) as response:
                return json.load(response)
        except (HTTPError, URLError) as exc:
            detail = exc.read(2048).decode(errors="replace") if isinstance(exc, HTTPError) else str(exc)
            raise RuntimeError(f"{path}: {detail}") from exc

    def identity(self):
        session = self.request("/sessions/current/status")["session"]
        return {key: session[key] for key in ("session_id", "session_epoch", "request_scope_epoch")}

    def bind(self, session):
        self.scope = urlencode(dict(session=session["session_id"], epoch=session["session_epoch"],
                                    request_scope_epoch=session["request_scope_epoch"]), quote_via=quote)


def fingerprint(path: Path) -> str:
    """Match the API's texture_archive_v2 fingerprint for a directory."""
    if path.is_symlink():
        raise ValueError(f"Symlinks are not supported in a source: {path}")
    if path.is_file():
        h = hashlib.sha256()
        with path.open("rb") as file:
            for chunk in iter(lambda: file.read(1024 * 1024), b""):
                h.update(chunk)
        return h.hexdigest()
    if not path.is_dir():
        raise FileNotFoundError(path)
    digest = hashlib.sha256(b"texture_archive_v2:")

    def visit(entry):
        if entry.is_symlink():
            raise ValueError(f"Symlink in source: {entry}")
        if entry.is_file():
            digest.update(b"file:")
            digest.update(struct.pack("<Q", entry.stat().st_size))
            digest.update(fingerprint(entry).encode("ascii"))
        elif entry.is_dir():
            children = sorted(entry.iterdir(), key=lambda p: os.fsencode(p.name))
            digest.update(b"dir:")
            digest.update(struct.pack("<Q", len(children)))
            for child in children:
                name = os.fsencode(child.name)
                digest.update(struct.pack("<Q", len(name)))
                digest.update(name)
                visit(child)
        else:
            raise ValueError(f"Unsupported source member: {entry}")

    visit(path)
    return digest.hexdigest()


def validate_requests(document: dict, server_root: Path, local_root: Path) -> tuple[dict, dict]:
    if not server_root.is_absolute() or ".." in server_root.parts:
        raise ValueError("Server result root must be an absolute path without '..'")
    local_root = local_root.resolve(strict=True)
    requests = document.get("requests")
    if not isinstance(requests, dict) or set(requests) != set(PAIRS):
        raise ValueError("Requests must contain exactly the four W0–W5 control pairs")
    from prepare_magnetic_waveguide_smoke import probe_settings, recipe_sha256, validate_recipe
    recipe = validate_recipe(document["recipe"]) if "recipe" in document else None
    expected_probes = probe_settings(recipe)
    sources = {}
    common_geometry = None
    for key, (src, ref, sc, rc, trap) in PAIRS.items():
        req = requests[key]
        protocol = (req.get("parameters") or {}).get("protocol") or {}
        if (req.get("operation") != "waveguide" or req.get("object_id") != "waveguide" or
                req.get("analysis_device") != "cpu" or
                (protocol.get("source_case"), protocol.get("reference_case"),
                 protocol.get("reference_has_matching_pinning_trap")) != (sc, rc, trap)):
            raise ValueError(f"{key}: unexpected operation, object, device or protocol")
        params = req["parameters"]
        probes = params.get("waveguide_probes") or {}
        common_probes = {k: v for k, v in probes.items() if k not in (
            "incident_equilibrium_frame_index", "incident_baseline_equilibrium_frame_index")}
        expected_digest = recipe_sha256(recipe) if recipe is not None else None
        if protocol.get("qualification_recipe_sha256") != expected_digest or common_probes != expected_probes:
            raise ValueError(f"{key}: probe configuration or recipe identity differs")
        geometry = (req.get("support"), params.get("waveguide"), common_probes)
        if common_geometry is None:
            common_geometry = geometry
        if geometry != common_geometry or not all(geometry):
            raise ValueError(f"{key}: controls must use the same guide and probe definitions")
        probes = params["waveguide_probes"]
        if (probes.get("equilibrium_frame_index") != probes.get("reference_equilibrium_frame_index")
                or probes.get("component") != "x" or probes.get("full_grid_is_waveguide") is not True
                or probes.get("mode_profiles") is not None):
            raise ValueError(f"{key}: unsupported probe or baseline configuration")
        for field, label in (("source", src), ("reference_source", ref)):
            spec = req.get(field) or {}
            path = Path(spec.get("path", ""))
            if spec.get("kind") != "artifact_path" or not path.is_absolute() or ".." in path.parts:
                raise ValueError(f"{key}: an absolute artifact path is required")
            relative = path.relative_to(server_root)
            if not relative.parts or relative.parts[0] != label + ".zarr":
                raise ValueError(f"{key}: {field} does not select {label}")
            local = (local_root / relative).resolve(strict=True)
            if not local.is_relative_to(local_root):
                raise ValueError(f"{key}: source escapes local result root")
            if spec.get("stage_id") != "propagate":
                raise ValueError(f"{key}: resolve actual propagation stores before submitting")
            entry = {"api": spec, "local": local}
            if label in sources and sources[label] != entry:
                raise ValueError(f"{label}: inconsistent source selection")
            sources[label] = entry
        incident = params.get("incident_sources")
        if incident is not None:
            if key not in ("w4_vs_w2", "w5_vs_w2") or set(incident) != {"W1", "W0"}:
                raise ValueError(f"{key}: invalid incident controls")
            direction = 1 if key == "w4_vs_w2" else -1
            if protocol.get("incident_drive_direction") != direction:
                raise ValueError(f"{key}: incident direction differs")
            for case, label in (("W1", "w1" if direction == 1 else "w1_reverse"), ("W0", "w0")):
                spec = incident[case]
                path = Path(spec.get("path", ""))
                if spec.get("kind") != "artifact_path" or not path.is_absolute() or ".." in path.parts:
                    raise ValueError(f"{key}: invalid {case} source")
                relative = path.relative_to(server_root)
                if not relative.parts or relative.parts[0] != label + ".zarr" or spec.get("stage_id") != "propagate":
                    raise ValueError(f"{key}: {case} does not select {label}")
                local = (local_root / relative).resolve(strict=True)
                if not local.is_relative_to(local_root):
                    raise ValueError(f"{key}: incident source escapes local result root")
                entry = {"api": spec, "local": local}
                if label in sources and sources[label] != entry:
                    raise ValueError(f"{label}: inconsistent source selection")
                sources[label] = entry
    controls = [requests[k]["parameters"].get("incident_sources") for k in ("w4_vs_w2", "w5_vs_w2")]
    if any(c is not None for c in controls) and not all(c is not None for c in controls):
        raise ValueError("Both directions require incident controls")
    if len({s["local"] for s in sources.values()}) != len(sources):
        raise ValueError("Each control must use a distinct saved field series")
    return requests, sources


def validate_job_recipe(result, request, recipe):
    """Check the API's reproducible worker specification against the frozen request."""
    from prepare_magnetic_waveguide_smoke import recipe_sha256
    manifest, job = result["manifest"], result["job"]
    if not job.get("cache_key") or manifest.get("cache_key") != job["cache_key"]:
        raise ValueError("API job and result cache identities differ")
    script = (manifest.get("provenance") or {}).get("python_script") or ""
    match = re.fullmatch(
        r"import json, base64\nfrom fullmag\.analysis\.textures\.worker import execute_texture_analysis_job\n"
        r"spec = json\.loads\(base64\.b64decode\('([A-Za-z0-9+/=]+)'\)\)\n"
        r"result = execute_texture_analysis_job\(spec\)\n", script)
    if not match:
        raise ValueError("API result lacks the reproducible worker specification")
    spec = json.loads(base64.b64decode(match.group(1), validate=True))
    expected = dict(request["parameters"])
    expected.pop("incident_sources", None)
    if (spec.get("parameters") != expected or spec.get("source_path") != request["source"]["path"]
            or spec.get("reference_path") != request["reference_source"]["path"]
            or spec.get("operation") != request["operation"]
            or spec.get("parameters", {}).get("protocol", {}).get("qualification_recipe_sha256") != recipe_sha256(recipe)):
        raise ValueError("API worker specification differs from the frozen recipe or sources")


def model_evidence(sources, models_dir: Path, server_root: Path, local_root: Path,
                   activation_dir: Path, device: str = "cpu", recipe=None) -> dict:
    """Bind the model to the completed run through its terminal DEV receipt."""
    from prepare_magnetic_waveguide_smoke import TEMPLATE, read_activation, render, resolve_run
    if device not in ("cpu", "gpu"):
        raise ValueError("Device must be cpu or gpu")
    template = TEMPLATE.read_text(encoding="utf-8")
    evidence, runs, requests = {}, set(), set()
    for name, source in sources.items():
        script = models_dir / (name + ".py")
        content = script.read_bytes()
        if content != render(template, name, server_root, device, recipe).encode("utf-8"):
            raise ValueError(f"{name}: model differs from the current authored generator")
        digest = hashlib.sha256(content).hexdigest()
        activation = read_activation(activation_dir, name)
        if activation["source_sha256"] != digest:
            raise ValueError(f"{name}: terminal activation identifies a different script")
        if activation["run_id"] in runs or activation["request_id"] in requests:
            raise ValueError(f"{name}: terminal activation identity was reused")
        runs.add(activation["run_id"])
        requests.add(activation["request_id"])
        selected = resolve_run(local_root / (name + ".zarr"), activation).resolve(strict=True)
        if selected != source["local"]:
            raise ValueError(f"{name}: request does not select the attested run")
        storage = json.loads((selected.parent / "output-storage.json").read_text(encoding="utf-8"))
        expected_output = server_root / (name + ".zarr") / selected.parent.parent.name / selected.parent.name
        if Path(storage["resolved"]["output_dir"]) != expected_output:
            raise ValueError(f"{name}: output storage path differs from the API path")
        manifests = list((selected / "stages").glob("stage_*_propagate/manifest.json"))
        if len(manifests) != 1:
            raise ValueError(f"{name}: expected one propagation stage manifest")
        stage = json.loads(manifests[0].read_text(encoding="utf-8"))
        provenance = stage.get("provenance") or {}
        if provenance.get("problem_name") != f"magnetic_textures_waveguide_smoke_{name}":
            raise ValueError(f"{name}: stage problem name differs from the authored model")
        engine = provenance.get("execution_engine")
        allowed = {"gpu": {"cuda_fdm", "fdm_cuda"},
                   "cpu": {"fdm_cpu", "fdm_cpu_reference", "fdm_cpu_native_hpc"}}[device]
        if engine not in allowed or provenance.get("lossy_fallback_used") is True:
            raise ValueError(f"{name}: execution engine does not confirm the requested {device} device")
        recorded = provenance.get("script_sha256") or provenance.get("source_script_sha256") or provenance.get("source_hash")
        if recorded is not None and recorded != digest:
            raise ValueError(f"{name}: stage script digest differs from the authored model")
        run = json.loads((selected.parent / "fullmag-run.json").read_text(encoding="utf-8"))
        evidence[name] = {"script_sha256": digest, "stage_manifest_sha256": fingerprint(manifests[0]),
                          "field_sample_count": stage["field_sample_count"], "activation": activation,
                          "output_run_id": run["run_id"], "stage_provenance": provenance,
                          "model_result_link_verified": True}
    return evidence


def run_job(api, session, request, timeout):
    if api.identity() != session:
        raise ValueError("Session changed before submitting a job")
    key = hashlib.sha256(json.dumps([session, request], sort_keys=True, allow_nan=False).encode()).hexdigest()
    job = api.request(JOBS, {**request, "idempotency_key": "waveguide-" + key})
    deadline = time.monotonic() + timeout
    while job.get("status") in ("queued", "running"):
        if time.monotonic() >= deadline:
            raise TimeoutError(f"Job {job.get('job_id')} remains {job.get('status')}")
        time.sleep(0.5)
        job = api.request(JOBS + "/" + quote(job["job_id"], safe=""))
    if job.get("status") != "completed" or not job.get("result_id"):
        raise RuntimeError(f"Job failed {job}")
    manifest = api.request(RESULTS + quote(job["result_id"], safe=""))
    if api.identity() != session:
        raise ValueError("Session changed while reading a job")
    return {"job": job, "manifest": manifest}


def finite_array(value, name):
    array = np.asarray(value, dtype=float)
    if not np.all(np.isfinite(array)):
        raise ValueError(f"{name} contains non-finite values")
    return array


def rms(values):
    return float(np.sqrt(np.mean(np.asarray(values, dtype=float) ** 2)))


def phase_direction_measurement(times, positions, signals, *, recipe, reverse=False, floor=1e-10):
    """Estimate signed sub-sample phase delay at the frozen drive frequency.

    Positive delay indicates phase advance in the selected propagation
    direction. It does not by itself establish the group velocity direction.
    """
    from prepare_magnetic_waveguide_smoke import validate_recipe
    recipe = validate_recipe(recipe)
    t, x, a = (finite_array(v, n) for v, n in ((times, "times"), (positions, "positions"), (signals, "signals")))
    if t.ndim != 1 or x.ndim != 1 or len(t) < 4 or len(x) < 3 or a.shape != (len(t), len(x)):
        raise ValueError("Invalid probe signal shape or clock")
    dt = float(np.median(np.diff(t)))
    if dt <= 0 or not np.allclose(np.diff(t), dt, rtol=1e-5, atol=0):
        raise ValueError("Phase measurement requires a uniform measured clock")
    if not math.isclose(dt, recipe["sample_period_s"], rel_tol=1e-5):
        raise ValueError("Measured clock differs from the frozen recipe")
    if not math.isclose(float(t[-1] - t[0]), recipe["duration_s"], rel_tol=1e-5, abs_tol=2*dt):
        raise ValueError("Measured duration differs from the frozen recipe")
    if reverse:
        x, a = x[::-1], a[:, ::-1]
    dx = np.abs(np.diff(x))
    if (not np.allclose(dx, recipe["probe_spacing_m"], rtol=1e-5, atol=0)
            or not (np.all(np.diff(x) > 0) or np.all(np.diff(x) < 0))):
        raise ValueError("Measured probe spacing differs from the frozen recipe")
    f = recipe["drive_frequency_hz"]
    phase = 2*np.pi*f*(t-t[0])
    design = np.column_stack((np.cos(phase), np.sin(phase), np.ones(len(t))))
    if np.linalg.matrix_rank(design) != 3:
        raise ValueError("Harmonic fit is under-resolved")
    coefficients = np.linalg.lstsq(design, a, rcond=None)[0]
    c = coefficients[0] - 1j * coefficients[1]
    fitted = design @ coefficients
    centered = a - np.mean(a, axis=0)
    residual = a - fitted
    total = np.sum(centered**2, axis=0)
    fraction = np.divide(1 - np.sum(residual**2, axis=0) / np.where(total > 0, total, 1),
                         np.ones_like(total))
    fraction[total <= 0] = 0
    harmonic_rms = np.abs(c) / np.sqrt(2)
    verified = bool((t[-1]-t[0])*f >= 4 and f*dt <= .2
                    and np.all(harmonic_rms > floor) and np.all(fraction >= .5))
    pairs = []
    for i, spacing in enumerate(dx):
        # Avoid producing a phase for an absent or unqualified signal.
        phase_step, sigma, alias_safe, positive = None, None, False, False
        if verified:
            phase_step = float(-np.angle(c[i+1] * np.conj(c[i])))
            # Conservative random-noise estimate. Systematic errors require
            # independent calibration and a finer-grid repeat.
            sigma = float(3*np.sqrt(2/len(t)) * np.sqrt(sum(
                (rms(residual[:, j]) / abs(c[j]))**2 for j in (i, i+1))))
            alias_safe = bool(abs(phase_step) + sigma < .8*np.pi
                              and abs(phase_step) <= recipe["max_abs_k_rad_m"] * spacing + sigma)
            positive = bool(alias_safe and phase_step > max(.1, sigma))
        pairs.append({"from_s_m": float(x[i]), "to_s_m": float(x[i+1]),
                      "phase_delay_rad": phase_step, "phase_uncertainty_rad": sigma,
                      "lag_s": None if phase_step is None else phase_step/(2*np.pi*f), "alias_safe": alias_safe,
                      "rms_from": rms(centered[:, i]), "rms_to": rms(centered[:, i+1]),
                      "positive_delay": positive})
    return {"probe_rms": [rms(centered[:, i]) for i in range(len(x))],
            "drive_frequency_hz": f, "frequency_resolution_hz": 1/(len(t)*dt),
            "recorded_drive_cycles": float((t[-1]-t[0])*f),
            "drive_band_rms": harmonic_rms.tolist(), "drive_band_power_fraction": fraction.tolist(),
            "drive_band_verified": verified, "pairs": pairs, "measurement_kind": "harmonic_phase_delay",
            "consistent_positive_delays": bool(pairs and all(p["positive_delay"] for p in pairs))}


def direction_measurement(times, positions, signals, reverse=False, floor=1e-10, recipe=None):
    if recipe is not None:
        return phase_direction_measurement(times, positions, signals, reverse=reverse, floor=floor, recipe=recipe)
    """Measure propagation between successive probes with a bounded lag search."""
    t = finite_array(times, "times")
    x = finite_array(positions, "positions")
    a = finite_array(signals, "signals")
    if t.ndim != 1 or len(t) < 4 or a.shape != (len(t), len(x)) or np.any(np.diff(t) <= 0):
        raise ValueError("Invalid probe signal shape or clock")
    dt = float(np.median(np.diff(t)))
    if not np.allclose(np.diff(t), dt, rtol=1e-5, atol=1e-20):
        raise ValueError("Directional lag requires a uniform measured clock")
    if reverse:
        x, a = x[::-1], a[:, ::-1]
    records = []
    # Restrict to less than half the authored 18 GHz period to limit cycle aliases.
    max_lag = min(len(t) // 4, int(0.49 / (DRIVE_FREQUENCY_HZ * dt)))
    for i in range(len(x) - 1):
        p, q = a[:, i] - np.mean(a[:, i]), a[:, i + 1] - np.mean(a[:, i + 1])
        candidates = []
        if min(rms(p), rms(q)) > floor and max_lag >= 1:
            for lag in range(-max_lag, max_lag + 1):
                left = p[max(0, -lag):len(p) - max(0, lag)]
                right = q[max(0, lag):len(q) - max(0, -lag)]
                scale = float(np.linalg.norm(left) * np.linalg.norm(right))
                if scale > 0:
                    candidates.append((float(left @ right / scale), lag))
        best = max(candidates, default=None)
        lag_s = None if best is None else best[1] * dt
        records.append({"from_s_m": float(x[i]), "to_s_m": float(x[i+1]),
                        "rms_from": rms(p), "rms_to": rms(q),
                        "lag_s": lag_s, "correlation": None if best is None else best[0],
                        "positive_delay": bool(best and best[0] >= 0.5 and best[1] > 0)})
    spectrum = np.abs(np.fft.rfft(a - np.mean(a, axis=0), axis=0))
    power = np.sum(spectrum**2, axis=1)
    peak = float(np.fft.rfftfreq(len(t), dt)[int(np.argmax(power[1:]) + 1)]) if np.max(power[1:]) > 0 else None
    # Parseval-normalized power at the drive band, evaluated independently at
    # every probe. Slow relaxation and broadband noise can also have positive
    # correlation lags, so lag alone cannot qualify the authored excitation.
    frequencies = np.fft.rfftfreq(len(t), dt)
    resolution = 1 / (len(t) * dt)
    weights = np.full(len(frequencies), 2.0)
    weights[0] = 1.0
    if len(t) % 2 == 0:
        weights[-1] = 1.0
    probe_power = spectrum**2 * weights[:, None] / len(t)**2
    band = (frequencies > 0) & (np.abs(frequencies - DRIVE_FREQUENCY_HZ) <= resolution)
    band_rms = np.sqrt(np.sum(probe_power[band], axis=0))
    total_power = np.sum(probe_power[1:], axis=0)
    fraction = np.divide(band_rms**2, total_power, out=np.zeros_like(total_power), where=total_power > 0)
    cycles = float((t[-1] - t[0]) * DRIVE_FREQUENCY_HZ)
    band_verified = bool(DRIVE_FREQUENCY_HZ < 0.5 / dt and cycles >= 4
                         and np.all(band_rms > floor) and np.all(fraction >= 0.5))
    return {"probe_rms": [rms(a[:, i]) for i in range(a.shape[1])],
            "dominant_frequency_hz": peak, "frequency_resolution_hz": resolution,
            "drive_frequency_hz": DRIVE_FREQUENCY_HZ, "recorded_drive_cycles": cycles,
            "drive_band_rms": band_rms.tolist(), "drive_band_power_fraction": fraction.tolist(),
            "drive_band_verified": band_verified,
            "pairs": records, "consistent_positive_delays": bool(records and all(r["positive_delay"] for r in records))}


def sections_for(source, request):
    return read_section_stream(source, request)[0]


def sections_and_location_proof(source, request):
    sections, stream = read_section_stream(source, request)
    return sections, stream.zarr_location_proof(source["api"]["path"])


def read_section_stream(source, request):
    from fullmag.analysis.textures import open_texture_source
    from fullmag.analysis.textures.transport import StraightWaveguide
    from fullmag.analysis.textures.waveguide_sources import read_waveguide_sections
    params = request["parameters"]
    g = params["waveguide"]
    guide = StraightWaveguide(tuple(g["origin_m"]), tuple(g["direction"]), g["length_m"], g["width_m"])
    stream = open_texture_source(source["local"], stage_id="propagate",
                                 dataset=source["api"].get("dataset_id"), object_id="waveguide", plane="xy")
    return read_waveguide_sections(stream.source, stream.support, guide, params["waveguide_probes"]), stream


def paired_harmonic_response(times, positions, transmitted, empty, *, recipe, floor,
                             core_summary=None, probe_exclusion_margin_m=10e-9):
    """Compare driven-minus-undriven phasors at matched downstream sections."""
    from prepare_magnetic_waveguide_smoke import validate_recipe
    recipe = validate_recipe(recipe)
    t, x, a, b = (finite_array(v, n) for v, n in (
        (times, "times"), (positions, "positions"), (transmitted, "texture"), (empty, "empty")))
    if (t.ndim != 1 or len(t) < 3 or x.ndim != 1 or not len(x)
            or a.shape != b.shape or a.shape != (len(t), len(x))
            or not math.isfinite(floor) or floor <= 0):
        raise ValueError("Invalid paired observation or amplitude floor")
    if not math.isfinite(probe_exclusion_margin_m) or probe_exclusion_margin_m < 0:
        raise ValueError("Invalid probe exclusion margin")
    core = None
    if isinstance(core_summary, dict) and core_summary.get("selected_track_id"):
        try:
            ct, cs, cr = (finite_array(core_summary[k], k) for k in ("times_s", "s_m", "radii_m"))
            amb = np.asarray(core_summary["projection_ambiguous"])
            if (ct.shape == cs.shape == cr.shape == t.shape and amb.shape == t.shape
                    and amb.dtype.kind == "b" and not np.any(amb) and np.all(cr > 0)
                    and np.allclose(ct, t, rtol=0, atol=max(np.min(np.diff(t))*1e-6, 1e-24))):
                core = (cs, cr)
        except (KeyError, TypeError, ValueError):
            pass
    dt, f = recipe["sample_period_s"], recipe["drive_frequency_hz"]
    if (not np.allclose(np.diff(t), dt, atol=0, rtol=1e-5)
            or not math.isclose(t[-1] - t[0], recipe["duration_s"], rel_tol=1e-5, abs_tol=2*dt)):
        raise ValueError("Paired clocks must match the measured recipe")
    windows = []
    # Exclude t0, then divide the remaining samples without reusing endpoints.
    width = (len(t) - 1) // 4
    if width * dt * f < 4 - 1e-7:
        return {"windows": [], "reason": "insufficient_periods_per_window"}
    for end in (len(t) - width, len(t)):
        sl = slice(end-width, end)
        phi = (2 * np.pi * f) * (t[sl] - t[0])
        design = np.column_stack((np.cos(phi), np.sin(phi), np.ones(width)))
        signals = np.column_stack((a[sl], b[sl]))
        coef, _, rank, _ = np.linalg.lstsq(design, signals, rcond=None)
        if rank != 3:
            raise ValueError("Paired harmonic design is rank deficient")
        c = coef[0] - 1j * coef[1]
        level = np.abs(c) / np.sqrt(2)
        err = np.mean((signals - design @ coef)**2, axis=0)
        var = np.var(signals, axis=0)
        fraction = 1 - np.divide(err, var, out=np.ones_like(err), where=var > 0)
        sections = []
        for i, pos in enumerate(x):
            j = i + len(x)
            clearance = None if core is None else float(np.min(np.abs(core[0][sl] - pos) - core[1][sl]))
            reason = ("missing_core_clearance" if clearance is None else
                      "probe_too_close_to_core" if clearance <= 0 or clearance < probe_exclusion_margin_m else
                      "insufficient_harmonic_signal" if min(level[i], level[j]) <= floor
                      or min(fraction[i], fraction[j]) < 0.5 else None)
            eligible = reason is None
            ratio = c[i] / c[j] if eligible else None
            sections.append({"position_m": float(pos), "minimum_core_clearance_m": clearance,
                             "accepted": eligible, "reason_code": reason,
                             "texture_rms_sqrt_m": float(level[i]), "empty_rms_sqrt_m": float(level[j]),
                             "texture_residual_rms_sqrt_m": float(np.sqrt(err[i])),
                             "empty_residual_rms_sqrt_m": float(np.sqrt(err[j])),
                             "texture_explained": float(fraction[i]), "empty_explained": float(fraction[j]),
                             "gain": float(abs(ratio)) if eligible else None,
                             "phase_rad": float(np.angle(ratio)) if eligible else None})
        windows.append({"first_time_s": float(t[sl][0]), "last_time_s": float(t[sl][-1]),
                        "sample_count": width, "sections": sections})
    return {"windows": windows, "frequency_hz": f, "basis": "exp(+iwt)", "power_normalized": False,
            "probe_exclusion_margin_m": probe_exclusion_margin_m,
            "selected_track_id": None if core is None else core_summary["selected_track_id"]}


def validate_field_completeness(manifest, frame_count):
    c = manifest.get("completeness") or {}
    if (c.get("is_complete") is not True or c.get("gap_count") != 0
            or c.get("planned_sample_count") != frame_count
            or c.get("recorded_sample_count") != frame_count or c.get("gaps") != []):
        raise ValueError("Field run is incomplete or does not match the measured clock")


def validate_w2_track_job(result, request, identity, expected_hash):
    """Bind the independent W2 track to the frozen request and reference archive."""
    manifest, job = result["manifest"], result["job"]
    if (not job.get("cache_key") or manifest.get("cache_key") != job["cache_key"]
            or manifest.get("operation") != "waveguide"
            or manifest["source"].get("content_sha256") != expected_hash
            or manifest["source"].get("source_id") != identity["manifest"]["source"].get("source_id")):
        raise ValueError("W2 track source or cache identity differs")
    script = (manifest.get("provenance") or {}).get("python_script") or ""
    match = re.fullmatch(
        r"import json, base64\nfrom fullmag\.analysis\.textures\.worker import execute_texture_analysis_job\n"
        r"spec = json\.loads\(base64\.b64decode\('([A-Za-z0-9+/=]+)'\)\)\n"
        r"result = execute_texture_analysis_job\(spec\)\n", script)
    if not match:
        raise ValueError("W2 track lacks a reproducible worker specification")
    spec = json.loads(base64.b64decode(match.group(1), validate=True))
    if (spec.get("operation") != "waveguide" or spec.get("source_path") != request["source"]["path"]
            or spec.get("stage_id") != request["source"].get("stage_id")
            or spec.get("dataset_id") != request["source"].get("dataset_id")
            or spec.get("object_id") != request.get("object_id")
            or any((spec.get("support") or {}).get(k) != v for k, v in request["support"].items())
            or (spec.get("support") or {}).get("flip_normal") is not False
            or any((spec.get("support") or {}).get(k) is not None for k in (
                "layer_index", "mask_id", "region_id", "roi_bounds_m", "slab_thickness_m", "slice_coordinate_m"))
            or spec.get("reference_path") is not None or spec.get("parameters") != request["parameters"]):
        raise ValueError("W2 track worker specification differs")


def w2_track_request(sources, requests):
    return {"operation": "waveguide", "source": sources["w2"]["api"], "object_id": "waveguide",
            "analysis_device": "cpu", "support": {"plane": "xy", "slice_mode": "midplane"},
            "parameters": {"waveguide": requests["w4_vs_w2"]["parameters"]["waveguide"]}}


TEXTURE_COVERAGE_SCHEMA = "fullmag.waveguide_texture_coverage.v1"
MOTION_REFERENCE_FRACTION = 1e-6


def texture_track_coverage(times, summaries, w2_summary, spacing_m):
    """Require one unambiguous, localized core at every recorded field time.

    A complete field archive does not imply a complete texture trajectory.
    The W2 track is measured independently and checked against the alignment
    used for W4/W5, rather than inferred from the displacement difference.
    """
    t = finite_array(times, "field clock")
    spacing = finite_array(spacing_m, "grid spacing")
    if t.ndim != 1 or len(t) < 3 or np.any(np.diff(t) <= 0):
        raise ValueError("Invalid field clock")
    if spacing.ndim != 1 or len(spacing) < 2 or np.any(spacing[:2] <= 0):
        raise ValueError("Invalid planar grid spacing")
    dt = float(np.min(np.diff(t)))
    time_tol = max(dt * 1e-6, 1e-24)
    position_tol = max(float(min(spacing[:2])) * 1e-12, 1e-22)
    result = {"schema": TEXTURE_COVERAGE_SCHEMA, "expected_count": len(t),
              "grid_spacing_m": spacing.tolist(), "motion_reference_fraction_of_h": MOTION_REFERENCE_FRACTION,
              "motion_reference_m": float(min(spacing[:2]) * MOTION_REFERENCE_FRACTION),
              "reference_is_physical_uncertainty": False, "tracks": {}, "alignment_verified": {}}
    arrays = {}
    for case, summary in (("w2", w2_summary), ("w3", summaries.get("w3_vs_w1_trap")),
                          ("w4", summaries.get("w4_vs_w2")), ("w5", summaries.get("w5_vs_w2"))):
        summary = summary or {}
        reasons = []
        raw_t = summary.get("times_s")
        count = len(raw_t) if isinstance(raw_t, (list, tuple, np.ndarray)) else 0
        diag = {"selected_track_id": summary.get("selected_track_id"), "sample_count": count,
                "first_time_s": None, "last_time_s": None, "complete": False, "reasons": reasons}
        result["tracks"][case] = diag
        if not isinstance(diag["selected_track_id"], str) or not diag["selected_track_id"]:
            reasons.append("missing_selected_track")
        if count:
            try:
                raw = finite_array(raw_t, case + " times")
                if raw.ndim == 1:
                    diag["first_time_s"], diag["last_time_s"] = float(raw[0]), float(raw[-1])
            except (TypeError, ValueError):
                reasons.append("invalid_track_clock")
        try:
            a = {k: finite_array(summary.get(k), case + " " + k)
                 for k in ("times_s", "s_m", "u_m", "charges_q", "radii_m",
                           "edge_clearance_m", "contour_edge_clearance_m")}
            if any(v.ndim != 1 or len(v) != count for v in a.values()) or count == 0:
                reasons.append("invalid_track_arrays")
            else:
                q = a["charges_q"]
                diag["charge_range"] = [float(np.min(q)), float(np.max(q))]
                if count != len(t) or not np.allclose(a["times_s"], t, rtol=0, atol=time_tol):
                    reasons.append("incomplete_or_misaligned_clock")
                if np.any(np.diff(a["times_s"]) <= 0):
                    reasons.append("nonmonotonic_clock")
                if np.any(np.abs(q) < .5) or np.any(np.abs(q) > 1.5) or np.any(q * q[0] <= 0):
                    reasons.append("invalid_or_changed_skyrmion_charge")
                if np.any(a["radii_m"] <= 0) or np.any(a["edge_clearance_m"] <= 0) or np.any(a["contour_edge_clearance_m"] <= 0):
                    reasons.append("invalid_radius_or_boundary")
                ambiguity = summary.get("projection_ambiguous")
                if (not isinstance(ambiguity, (list, tuple, np.ndarray)) or len(ambiguity) != count
                        or any(not isinstance(v, (bool, np.bool_)) or v for v in ambiguity)):
                    reasons.append("ambiguous_projection")
                arrays[case] = a
        except (TypeError, ValueError):
            reasons.append("missing_or_nonfinite_track_data")
        diag["complete"] = not reasons
    if all(d["complete"] for d in result["tracks"].values()):
        qsign = np.sign(arrays["w2"]["charges_q"][0])
        for case in ("w3", "w4", "w5"):
            if np.sign(arrays[case]["charges_q"][0]) != qsign:
                result["tracks"][case]["reasons"].append("charge_sign_differs_from_w2")
                result["tracks"][case]["complete"] = False
    for case in ("w4", "w5"):
        key = case + "_vs_w2"
        align = (summaries.get(key) or {}).get("control_alignment") or {}
        ok = False
        if result["tracks"][case]["complete"] and result["tracks"]["w2"]["complete"]:
            try:
                at = finite_array(align.get("times_s"), key + " alignment clock")
                ds = finite_array(align.get("net_wave_displacement_s_m"), key + " longitudinal alignment")
                du = finite_array(align.get("net_wave_displacement_u_m"), key + " transverse alignment")
                if (at.shape == ds.shape == du.shape == t.shape and np.allclose(at, t, rtol=0, atol=time_tol)):
                    c, r = arrays[case], arrays["w2"]
                    expected_s = (c["s_m"] - c["s_m"][0]) - (r["s_m"] - r["s_m"][0])
                    expected_u = (c["u_m"] - c["u_m"][0]) - (r["u_m"] - r["u_m"][0])
                    ok = bool(np.allclose(ds, expected_s, rtol=1e-7, atol=position_tol)
                              and np.allclose(du, expected_u, rtol=1e-7, atol=position_tol))
            except (TypeError, ValueError):
                pass
        result["alignment_verified"][case] = ok
    result["complete"] = (all(d["complete"] for d in result["tracks"].values())
                          and all(result["alignment_verified"].values()))
    return result


def measured_protocol(sections: dict, summaries: dict, floor: float, recipe=None, w2_summary=None) -> dict:
    """Calculate differences on identical recorded clocks and geometries."""
    base = sections["w0"]
    for name, section in sections.items():
        for key in ("times_s", "left_planes_m", "right_planes_m"):
            a, b = finite_array(base[key], key), finite_array(section[key], key)
            if a.shape != b.shape or not np.allclose(a, b, rtol=1e-9, atol=1e-18):
                raise ValueError(f"{name}: {key} differs from W0")
        if section["geometry"] != base["geometry"] or section["component"] != base["component"]:
            raise ValueError(f"{name}: probe geometry or component differs")
    t = base["times_s"]
    left, right = base["left_planes_m"], base["right_planes_m"]

    def signal(name, side):
        a = finite_array(sections[name][side + "_branch_signals"], name)
        if a.ndim != 3 or a.shape[2] < 1:
            raise ValueError(f"{name}: invalid projected branch signals")
        return a[:, :, 0]

    def difference(weights, side):
        return sum(weight * signal(name, side) for name, weight in weights.items())

    incident = {side: difference({"w1": 1, "w0": -1}, side) for side in ("left", "right")}
    reverse = {side: difference({"w5": 1, "w2": -1}, side) for side in ("left", "right")}
    reverse_incident = ({side: difference({"w1_reverse": 1, "w0": -1}, side)
                         for side in ("left", "right")} if "w1_reverse" in sections else None)
    back = {side: difference({"w4": 1, "w2": -1, "w1": -1, "w0": 1}, side)
            for side in ("left", "right")}
    pinned = {side: difference({"w3": 1, "w1_trap": -1}, side) for side in ("left", "right")}
    response = {}
    coverage = texture_track_coverage(t, summaries, w2_summary, base["geometry"]["spacing_m"])
    if recipe is not None and coverage["complete"]:
        response["w4_over_w1"] = paired_harmonic_response(
            t, right, difference({"w4": 1, "w2": -1}, "right"), incident["right"], recipe=recipe, floor=floor,
            core_summary=summaries["w4_vs_w2"])
        if reverse_incident is not None:
            response["w5_over_w1_reverse"] = paired_harmonic_response(
                t, left, reverse["left"], reverse_incident["left"], recipe=recipe, floor=floor,
                core_summary=summaries["w5_vs_w2"])
    motion = {}
    if coverage["complete"]:
        for label, key in (("w4", "w4_vs_w2"), ("w5", "w5_vs_w2")):
            summary = summaries[key]
            alignment = summary["control_alignment"]
            ds = finite_array(alignment["net_wave_displacement_s_m"], key)
            du = finite_array(alignment["net_wave_displacement_u_m"], key)
            motion[label] = {"times_s": alignment["times_s"],
                             "net_longitudinal_final_m": float(ds[-1]),
                             "net_transverse_final_m": float(du[-1]),
                             "max_abs_longitudinal_m": float(np.max(np.abs(ds))),
                             "warnings": alignment.get("warnings", []),
                             "selected_track_id": summary["selected_track_id"],
                             "charges_q": summary.get("charges_q")}
    arithmetic_motion = (all(v["max_abs_longitudinal_m"] > 0 for v in motion.values())
                         if motion else None)
    threshold_motion = (all(v["max_abs_longitudinal_m"] > coverage["motion_reference_m"] for v in motion.values())
                        if motion else None)
    field_diagnostics = {
        "w5_minus_w2_direction": direction_measurement(t, right, reverse["right"], reverse=True, floor=floor, recipe=recipe),
        "w3_minus_w1_trap_rms": {s: [rms(v[:, i]) for i in range(v.shape[1])] for s, v in pinned.items()},
        "factorial_w4_w2_w1_w0_rms": {s: [rms(v[:, i]) for i in range(v.shape[1])] for s, v in back.items()},
        "factorial_residual_above_floor": any(rms(v) > floor for v in back.values()),
    }
    return {
        "time_begin_s": float(t[0]), "time_end_s": float(t[-1]), "frame_count": len(t),
        "branch_signal_units": "sqrt(m)", "signal_floor_sqrt_m": floor,
        "incident_w1_minus_w0": direction_measurement(t, left, incident["left"], floor=floor, recipe=recipe),
        "reverse_w5_minus_w2": field_diagnostics["w5_minus_w2_direction"] if coverage["complete"] else None,
        "field_diagnostics": field_diagnostics,
        "texture_track_coverage": coverage,
        "reverse_incident_w1_minus_w0": (direction_measurement(t, right, reverse_incident["right"],
            reverse=True, floor=floor, recipe=recipe) if reverse_incident is not None else None),
        "pinned_w3_minus_w1_trap_rms": field_diagnostics["w3_minus_w1_trap_rms"] if coverage["complete"] else None,
        "wave_response_factorial_w4_w2_w1_w0_rms": field_diagnostics["factorial_w4_w2_w1_w0_rms"] if coverage["complete"] else None,
        "texture_motion_vs_w2": motion if coverage["complete"] else None,
        "downstream_field_response": response if coverage["complete"] else None,
        "nonzero_net_motion_in_both_directions": arithmetic_motion,
        "motion_above_reference_threshold_in_both_directions": threshold_motion,
        "factorial_wavefield_residual_above_floor": field_diagnostics["factorial_residual_above_floor"],
        "bidirectional_causal_coupling_verified": False,
        "force_attributed": False, "flux_normalized_scattering": False, "steady_state_verified": False,
        "limitations": [
            "The factorial field difference can contain intrinsic texture dynamics and nonlinear drive response.",
            "W3 versus W1_trap includes the static texture and relaxation after each frame-zero subtraction.",
            "Reverse reciprocity requires a reversed empty-guide control and independent flux calibration.",
            "Probe correlations can alias by a cycle. The lag search is restricted to half a drive period.",
            "Nonzero displacement or field residual alone does not establish a causal force or convergence.",
        ],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--requests", type=Path, required=True, help="Resolved W0–W5 request JSON")
    parser.add_argument("--port", type=int, required=True, help="Isolated DEV API loopback port")
    parser.add_argument("--server-results-dir", type=Path, required=True)
    parser.add_argument("--local-results-dir", type=Path, required=True)
    parser.add_argument("--models-dir", type=Path, required=True,
                        help="Directory containing the generated W0–W5 Python scripts")
    parser.add_argument("--device", choices=("cpu", "gpu"), default="cpu",
                        help="Device used when generating and running the models")
    parser.add_argument("--activation-dir", type=Path, required=True,
                        help="Terminal DEV activation JSON files named <label>.json")
    parser.add_argument("--output", type=Path, required=True, help="New evidence JSON")
    parser.add_argument("--dispersion-evidence", type=Path, help="Exact report bound to a non-default recipe")
    parser.add_argument("--timeout", type=float, default=600, help="Maximum seconds per analysis job")
    parser.add_argument("--signal-floor", type=float, default=1e-10,
                        help="Minimum projected branch amplitude in sqrt(m)")
    args = parser.parse_args()
    if args.output.exists() or not all(math.isfinite(x) and x > 0 for x in (args.timeout, args.signal_floor)):
        parser.error("Use a new output file and finite positive timeout and signal floor")
    document = json.loads(args.requests.read_text(encoding="utf-8"))
    from prepare_magnetic_waveguide_smoke import recipe_sha256, validate_recipe, verify_dispersion_evidence
    recipe = validate_recipe(document["recipe"]) if "recipe" in document else None
    if bool(recipe) != bool(args.dispersion_evidence):
        parser.error("--dispersion-evidence is required exactly when the requests contain a recipe")
    if recipe is not None:
        verify_dispersion_evidence(recipe, args.dispersion_evidence)
    requests, sources = validate_requests(document, args.server_results_dir, args.local_results_dir)
    models = model_evidence(sources, args.models_dir, args.server_results_dir,
                            args.local_results_dir, args.activation_dir, args.device, recipe)
    hashes = {name: fingerprint(source["local"]) for name, source in sources.items()}
    api = API(args.port)
    session = api.identity()
    api.bind(session)
    evidence = {"schema": "fullmag.waveguide_series_qualification.v1", "session": session,
                "requests_sha256": hashlib.sha256(args.requests.read_bytes()).hexdigest(),
                "sources": {name: {"path": s["api"]["path"], "local_sha256": hashes[name]}
                            for name, s in sources.items()},
                "models": models, "jobs": {}, "reference_identity_jobs": {}, "texture_track_jobs": {}, "measurements": None, "errors": [],
                "qualification_recipe_sha256": recipe_sha256(recipe) if recipe is not None else None}
    summaries = {}
    # Three references never appear as primary sources. A single-frame detect
    # job exposes their API-side content hashes without tracking entire series.
    for name in ("w0", "w1_trap", "w2", *(("w1_reverse",) if "w1_reverse" in sources else ())):
        request = {"operation": "detect", "source": sources[name]["api"], "object_id": "waveguide",
                   "analysis_device": "cpu", "support": {"plane": "xy", "slice_mode": "midplane"}}
        try:
            result = run_job(api, session, request, args.timeout)
            evidence["reference_identity_jobs"][name] = result
            if result["manifest"]["source"]["content_sha256"] != hashes[name]:
                raise ValueError(f"{name}: API and host content fingerprints differ")
        except (ValueError, KeyError, RuntimeError, TimeoutError) as exc:
            evidence["errors"].append(f"{name}: {exc}")
    for key, request in requests.items():
        src = PAIRS[key][0]
        try:
            result = run_job(api, session, request, args.timeout)
            evidence["jobs"][key] = result
            manifest = result["manifest"]
            if recipe is not None:
                validate_job_recipe(result, request, recipe)
            if manifest["source"]["content_sha256"] != hashes[src]:
                raise ValueError(f"{src}: API and host content fingerprints differ")
            if not manifest["completeness"]["is_complete"]:
                raise ValueError(f"{key}: incomplete analysis")
            summary = manifest["summary"]
            provenance = summary.get("protocol_provenance") or {}
            if (provenance.get("source_case"), provenance.get("reference_case")) != PAIRS[key][2:4]:
                raise ValueError(f"{key}: protocol provenance differs")
            summaries[key] = summary
        except (ValueError, KeyError, RuntimeError, TimeoutError) as exc:
            evidence["errors"].append(f"{key}: {exc}")
    if not evidence["errors"]:
        try:
            track_request = w2_track_request(sources, requests)
            result = run_job(api, session, track_request, args.timeout)
            evidence["texture_track_jobs"]["w2"] = result
            manifest = result["manifest"]
            validate_w2_track_job(result, track_request, evidence["reference_identity_jobs"]["w2"], hashes["w2"])
            sections = {}
            for key, request in requests.items():
                src, ref = PAIRS[key][:2]
                names = [src, ref]
                if key == "w5_vs_w2" and "w1_reverse" in sources:
                    names.append("w1_reverse")
                for name in names:
                    if name not in sections:
                        sections[name] = sections_for(sources[name], request)
            frame_count = len(sections["w0"]["times_s"])
            for job in (*evidence["jobs"].values(), evidence["texture_track_jobs"]["w2"]):
                validate_field_completeness(job["manifest"], frame_count)
            evidence["measurements"] = measured_protocol(
                sections, summaries, args.signal_floor, recipe, evidence["texture_track_jobs"]["w2"]["manifest"]["summary"])
            if any(fingerprint(s["local"]) != hashes[name] for name, s in sources.items()):
                raise ValueError("A local source changed during qualification")
        except (ValueError, KeyError, RuntimeError, OSError) as exc:
            evidence["errors"].append(f"measurement: {exc}")
            evidence["measurements"] = None
    m = evidence["measurements"]
    gates = {
        "api_and_host_sources_match": not evidence["errors"],
        "field_runs_complete": bool(m),
        "incident_delays_consistent": bool(m and m["incident_w1_minus_w0"]["consistent_positive_delays"]
                                           and m["incident_w1_minus_w0"]["drive_band_verified"]),
        "reverse_empty_delays_consistent": bool(m and m["reverse_incident_w1_minus_w0"]
                                                 and m["reverse_incident_w1_minus_w0"]["drive_band_verified"]
                                                 and m["reverse_incident_w1_minus_w0"]["consistent_positive_delays"]),
        "reverse_case_difference_delays_consistent": bool(m and m["field_diagnostics"]["w5_minus_w2_direction"]["consistent_positive_delays"]
                                          and m["field_diagnostics"]["w5_minus_w2_direction"]["drive_band_verified"]),
        "texture_tracks_complete": bool(m and m["texture_track_coverage"]["complete"]),
        "motion_above_reference_both_directions": bool(m and m["motion_above_reference_threshold_in_both_directions"]),
        "factorial_residual_above_floor": bool(m and m["factorial_wavefield_residual_above_floor"]),
        "model_result_links_verified": all(v["model_result_link_verified"] for v in models.values()),
    }
    evidence["measurement_gates"] = gates
    evidence["status"] = ("not_verified" if evidence["errors"] else
                          "measurement_gates_passed" if all(gates.values()) else "measured_unqualified")
    with args.output.open("x", encoding="utf-8") as file:
        json.dump(evidence, file, indent=2, allow_nan=False)
        file.write("\n")
    print(json.dumps({"status": evidence["status"], "measurements": evidence["measurements"],
                      "errors": evidence["errors"], "output": str(args.output)}, indent=2, allow_nan=False))
    return 2 if evidence["errors"] else (0 if all(gates.values()) else 3)


if __name__ == "__main__":
    raise SystemExit(main())
