#!/usr/bin/env python3
"""Verify a completed W4 field through the public texture API and a local Zarr read.

Requires the Fullmag Python package and NumPy. Only analysis jobs are submitted.
The host and server paths must refer to the same completed output tree.
"""
from __future__ import annotations

import argparse
import ast
import hashlib
import json
import math
from pathlib import Path
import struct
from urllib.parse import quote
from urllib.request import Request

import numpy as np

from verify_magnetic_waveguide_series import API, RESULTS, fingerprint, run_job

# The drive and the observed dominant texture component are distinct.
FREQUENCY_HZ = 62.5e9
FIT_FREQUENCY_HZ = 7.5e9
DT_S = 1e-12
FRAME_COUNT = 801
GUIDE = {"kind": "straight", "origin_m": [-400e-9, 0.0], "direction": [1.0, 0.0],
         "length_m": 800e-9, "width_m": 160e-9}
MAP = {"s_range_m": [150e-9, 650e-9], "s_samples": 64, "transverse_samples": 8,
       "component": "x", "start_index": 0, "sample_count": FRAME_COUNT,
       "equilibrium_frame_index": 0, "window_samples": 128, "hop_samples": 64}
BLOCKS = {"times_block_id": ("waveguide_map_times", "s"),
          "s_block_id": ("waveguide_map_s", "m"),
          "frequencies_block_id": ("waveguide_map_frequencies", "Hz"),
          "map_block_id": ("waveguide_map_values", "1"),
          "map_valid_block_id": ("waveguide_map_valid", "1"),
          "spectra_block_id": ("waveguide_map_spectra", "1"),
          "spectra_valid_block_id": ("waveguide_map_spectra_valid", "1")}
MAX_BLOCK = 8 * 1024**2
MAX_TOTAL = 16 * 1024**2


def resolve_source(root: Path, activation_dir: Path, relative: str | None = None):
    """Bind the completed W4 store to its successful managed activation and model."""
    from prepare_magnetic_waveguide_smoke import read_activation, resolve_run

    if root.is_symlink() or activation_dir.is_symlink():
        raise ValueError("Linked W4 roots or activation directories are not accepted")
    root = root.resolve(strict=True)
    activation = read_activation(activation_dir, "w4")
    model = root.parent / "w4.py"
    if model.is_symlink() or not model.is_file():
        raise ValueError("Missing or linked W4 model")
    model_bytes = model.read_bytes()
    if hashlib.sha256(model_bytes).hexdigest() != activation["source_sha256"]:
        raise ValueError("W4 model differs from its terminal activation")
    constants = {}
    for node in ast.parse(model_bytes).body:
        if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
            if node.targets[0].id in ("CASE", "DRIVE_FREQ_HZ", "PROPAGATE_UNTIL_S", "PROBE_SAMPLE_DT_S", "SOURCE_SIGN"):
                constants[node.targets[0].id] = ast.literal_eval(node.value)
    if constants != {"CASE": "W4", "DRIVE_FREQ_HZ": FREQUENCY_HZ, "PROPAGATE_UNTIL_S": 8e-10,
                     "PROBE_SAMPLE_DT_S": DT_S, "SOURCE_SIGN": -1.0}:
        raise ValueError("W4 model does not match the requested physical recipe")
    selected = resolve_run(root, activation).resolve(strict=True)
    if not selected.is_relative_to(root):
        raise ValueError("Selected W4 source escapes the output root")
    if relative is not None:
        rel = Path(relative)
        if rel.is_absolute() or ".." in rel.parts or root / rel != selected:
            raise ValueError("Explicit source differs from the activated W4 run")
    manifests = list((selected / "stages").glob("stage_*_propagate/manifest.json"))
    if len(manifests) != 1:
        raise ValueError("Missing unique propagation manifest")
    stage = json.loads(manifests[0].read_text())
    if (stage.get("stage_id") != "propagate" or stage.get("complete") is not True
            or (stage.get("provenance") or {}).get("problem_name") != "magnetic_textures_waveguide_smoke_w4"):
        raise ValueError("Propagation stage does not identify the W4 model")
    return selected, activation


def decode_block(blob: bytes, headers, descriptor: dict, expected_id: str, units: str):
    """Validate both digests, the wire format, headers and bounds before decoding."""
    if (descriptor.get("block_id") != expected_id or descriptor.get("codec") != "FMTB.v1"
            or descriptor.get("dtype") != "float64_le" or descriptor.get("units") != units):
        raise ValueError("Unexpected binary descriptor")
    shape = descriptor.get("shape")
    if (not isinstance(shape, list) or not 1 <= len(shape) <= 4
            or any(type(n) is not int or n <= 0 for n in shape)):
        raise ValueError("Invalid binary shape")
    length = 48 + 8 * len(shape) + 8 * math.prod(shape)
    if length > MAX_BLOCK or descriptor.get("byte_length") != length or len(blob) != length:
        raise ValueError("Invalid binary length")
    digest = hashlib.sha256(blob).hexdigest()
    expected_headers = {"x-fullmag-codec": "FMTB.v1", "x-fullmag-dtype": "float64_le",
                        "x-fullmag-shape": ",".join(map(str, shape)), "x-fullmag-units": units,
                        "x-fullmag-sha256": digest}
    if descriptor.get("sha256") != digest or any(headers.get(k) != v for k, v in expected_headers.items()):
        raise ValueError("Binary descriptor or response headers differ")
    if blob[:8] != b"FMTB.v1\0" or struct.unpack_from("<II", blob, 8) != (1, len(shape)):
        raise ValueError("Invalid FMTB header")
    if list(struct.unpack_from("<" + "Q" * len(shape), blob, 16)) != shape:
        raise ValueError("FMTB shape mismatch")
    offset = 16 + 8 * len(shape)
    payload = blob[offset + 32:]
    if hashlib.sha256(payload).digest() != blob[offset:offset + 32]:
        raise ValueError("FMTB payload digest mismatch")
    values = np.frombuffer(payload, dtype="<f8").reshape(shape)
    if not np.isfinite(values).all():
        raise ValueError("Non-finite waveguide map block")
    return values


def fetch_blocks(api, manifest):
    meta = manifest["summary"]["waveguide_map"]
    if (meta.get("schema") != "waveguide_map.v1" or meta.get("component") != "x"
            or (meta.get("units"), meta.get("s_unit"), meta.get("time_unit"), meta.get("frequency_unit"))
            != ("1", "m", "s", "Hz") or meta.get("window_function") != "hann"
            or meta.get("spectral_normalization") != "one_sided_mean_square_per_bin"
            or meta.get("source_id") is None or meta.get("object_id") != "waveguide"
            or meta.get("propagation_direction") is not None
            or meta.get("equilibrium_frame_index") != 0 or meta.get("start_index") != 0
            or meta.get("transverse_samples") != MAP["transverse_samples"]
            or meta.get("s_range_m") != MAP["s_range_m"]):
        raise ValueError("Unexpected waveguide map provenance")
    descriptors = manifest["blocks"]
    by_id = {d["block_id"]: d for d in descriptors}
    if len(by_id) != len(descriptors):
        raise ValueError("Duplicate binary descriptor")
    selected = []
    for key, (block, units) in BLOCKS.items():
        if meta.get(key) != block or block not in by_id:
            raise ValueError(f"Missing waveguide block {key}")
        d = by_id[block]
        if type(d.get("byte_length")) is not int or not 0 < d["byte_length"] <= MAX_BLOCK:
            raise ValueError("Block exceeds transfer budget")
        selected.append((key, block, units, d))
    if sum(d["byte_length"] for _, _, _, d in selected) > MAX_TOTAL:
        raise ValueError("Waveguide blocks exceed total transfer budget")
    arrays = {}
    for key, block, units, d in selected:
        path = RESULTS + quote(manifest["result_id"], safe="") + "/blocks/" + quote(block, safe="")
        headers = {"Accept": "application/octet-stream", "Cache-Control": "no-store"}
        if api.scope:
            headers["x-fullmag-session-scope"] = api.scope
        with api.opener.open(Request(api.base + path, headers=headers), timeout=30) as response:
            blob = response.read(MAX_BLOCK + 1)
            received_headers = response.headers
        arrays[key] = decode_block(blob, received_headers, d, block, units)
    return meta, arrays


def all_samples(api, result_id):
    path = RESULTS + quote(result_id, safe="") + "/tracks"
    offset, samples, tracks = 0, [], None
    while True:
        page = api.request(f"{path}?limit=10000&offset={offset}")
        if page["result_id"] != result_id or page["offset"] != offset:
            raise ValueError("Track page identity mismatch")
        if tracks is None:
            tracks, total = page["tracks"], page["total_samples"]
        elif total != page["total_samples"]:
            raise ValueError("Track pages changed during read")
        samples.extend(page["samples"])
        offset += len(page["samples"])
        if offset == total:
            return tracks, samples
        if not page["samples"] or offset > total or offset > 1_000_000:
            raise ValueError("Invalid track pagination")


def select_track(tracks, samples, times, track_id=None, segment_id=None):
    """Select a complete, unambiguous segment and retain its API frame IDs."""
    by_key = {}
    for sample in samples:
        key = (sample["track_id"], sample["segment_id"])
        by_key.setdefault(key, []).append(sample)
    valid = []
    for (tid, sid), rows in by_key.items():
        if track_id is not None and tid != track_id or segment_id is not None and sid != segment_id:
            continue
        rows.sort(key=lambda s: s["sequence"])
        if len(rows) != len(times) or [s["sequence"] for s in rows] != list(range(len(times))):
            continue
        if len({s["frame_id"] for s in rows}) != len(rows) or len({s["detection_id"] for s in rows}) != len(rows):
            raise ValueError("Repeated frame or detection identity in selected track")
        for row, t in zip(rows, times):
            if (not row["frame_id"] or not row["detection_id"] or row.get("q_local") is None
                    or not math.isfinite(row["q_local"]) or not math.isclose(row["source_time_s"], t,
                                                                            rel_tol=1e-8, abs_tol=1e-22)
                    or not np.isfinite(row["wrapped_m"]).all() or not np.isfinite(row["unwrapped_m"]).all()):
                raise ValueError("Unqualified track sample or mismatched physical time")
        if any(t["track_id"] == tid and t["object_id"] == "waveguide" for t in tracks):
            valid.append((tid, sid, rows))
    if len(valid) != 1:
        raise ValueError(f"Expected one complete selected waveguide track segment, found {len(valid)}; "
                         "use --track-id and --segment-id if needed")
    return valid[0]


def sample_geometry(support, positions, count):
    """Independent straight-guide bilinear stencil in physical coordinates."""
    if support.plane != "xy" or support.orientation_sign != 1 or support.discretization != "fdm":
        raise ValueError("Expected an oriented XY FDM plane")
    nx, ny = support.grid_shape_uv
    dx, dy = support.cell_size_uv_m
    ox, oy, _ = support.origin_m
    if min(nx, ny) < 3 or min(dx, dy) <= 0:
        raise ValueError("Invalid physical support")
    mask = (np.ones((ny, nx), dtype=bool) if support.active_mask is None
            else np.asarray(support.active_mask, dtype=bool))
    if mask.shape != (ny, nx) or not mask.any():
        raise ValueError("Invalid active mask")
    x = np.broadcast_to((GUIDE["origin_m"][0] + positions[:, None] - ox) / dx - 0.5,
                        (len(positions), count))
    y = np.broadcast_to((GUIDE["origin_m"][1] + ((np.arange(count) + 0.5) / count - 0.5)
                         * GUIDE["width_m"] - oy) / dy - 0.5, x.shape)
    valid = (x >= 0) & (x <= nx - 1) & (y >= 0) & (y <= ny - 1)
    if support.roi_bounds_uv_m is not None:
        u0, u1, v0, v1 = support.roi_bounds_uv_m
        xp, yp = ox + (x + .5) * dx, oy + (y + .5) * dy
        valid &= (xp >= u0) & (xp <= u1) & (yp >= v0) & (yp <= v1)
    x, y = np.clip(x, 0, nx - 1), np.clip(y, 0, ny - 1)
    x0, y0 = x.astype(int), y.astype(int)
    x1, y1 = np.minimum(x0 + 1, nx - 1), np.minimum(y0 + 1, ny - 1)
    valid &= mask[y0, x0] & mask[y0, x1] & mask[y1, x0] & mask[y1, x1]
    return (x0, x1, y0, y1, x - x0, y - y0), valid.all(axis=1), mask


def sample_component(field, geometry):
    (x0, x1, y0, y1, wx, wy), valid, _ = geometry
    a = field[..., 0]
    v = ((1 - wx) * (1 - wy) * a[y0, x0] + wx * (1 - wy) * a[y0, x1]
         + (1 - wx) * wy * a[y1, x0] + wx * wy * a[y1, x1])
    good = valid & np.isfinite(v).all(axis=1)
    return np.where(good, np.mean(v, axis=1), 0.0), good


def map_spectra(times, measured, valid, win, hop):
    """Independent Hann-window one-sided power, complete windows only."""
    dt = np.diff(times)
    if len(dt) < 1 or np.any(dt <= 0) or not np.allclose(dt, dt[0], rtol=1e-6, atol=abs(dt[0])*1e-9):
        raise ValueError("Nonuniform or nonmonotone clock")
    window = np.hanning(win)
    windows, powers, masks = [], [], []
    for start in range(0, len(times) - win + 1, hop):
        end = start + win
        complete = valid[start:end].all(axis=0)
        fft = np.fft.rfft(window[:, None] * measured[start:end], axis=0)
        power = (abs(fft)**2 / (win * np.dot(window, window))).T
        power[:, 1:-1 if win % 2 == 0 else None] *= 2
        powers.append(np.where(complete[:, None], power, 0.0))
        masks.append(np.broadcast_to(complete[:, None], power.shape).astype(float))
        windows.append({"start_index": start, "end_index_exclusive": end,
                        "center_time_s": float((times[start] + times[end-1]) / 2)})
    return np.fft.rfftfreq(win, d=float(dt[0])), np.stack(powers), np.stack(masks), windows


def independent_fields(stream, times, positions, *, frequency_hz=FREQUENCY_HZ,
                       require_qualified=True, dft_report=None):
    """Read each native frame once. Fit by QR, independently of the worker's normal equations."""
    times = np.asarray(times, dtype=float)
    dt = np.diff(times)
    if (times.ndim != 1 or len(dt) < 3 or not np.isfinite(times).all() or np.any(dt <= 0)
            or not np.allclose(dt, dt[0], rtol=1e-6, atol=abs(dt[0])*1e-9)
            or not math.isfinite(frequency_hz) or not 0 < frequency_hz * dt[0] <= 0.2
            or frequency_hz * (times[-1] - times[0]) < 4):
        raise ValueError("Invalid clock or unresolved harmonic frequency")
    support = stream.support
    geometry = sample_geometry(support, positions, MAP["transverse_samples"])
    mask = geometry[2]
    phase = 2 * np.pi * frequency_hz * (times - times[0])
    # A separate 800-sample DFT excludes the duplicated endpoint. It is
    # diagnostic evidence for this bin, independent of the 801-frame fit.
    dft_n = len(times) - 1
    dft_cycles = frequency_hz * float(times[-1] - times[0])
    dft_sum = np.zeros((int(mask.sum()), 3), dtype=complex) if dft_report is not None else None
    dft_delta_sum = np.zeros((int(mask.sum()), 3)) if dft_report is not None else None
    dft_sq = 0.0
    if dft_report is not None and (dft_n < 4 or not math.isclose(dft_cycles, round(dft_cycles), abs_tol=1e-8)
                                   or not 0 < dft_cycles < dft_n / 2):
        raise ValueError("DFT comparison requires a resolved interior integer frequency bin")
    design = np.column_stack((np.ones(len(times)), np.cos(phase), np.sin(phase)))
    q, r = np.linalg.qr(design, mode="reduced")
    if np.linalg.cond(r) > 100:
        raise ValueError("Ill-conditioned independent harmonic fit")
    qty = np.zeros((3, int(mask.sum()), 3))
    total_sq = 0.0
    values, valid = [], []
    first = reference = None
    count = 0
    for i, frame in enumerate(stream):
        if i >= len(times) or frame.sequence != i or frame.time_kind != "physical_s" or frame.quality != "ok":
            raise ValueError("Unqualified native frame or clock")
        if not math.isclose(frame.source_time_s, float(times[i]), rel_tol=1e-8, abs_tol=1e-22):
            raise ValueError("Native clock differs from API clock")
        field = np.asarray(frame.magnetization, dtype=float)
        if field.shape != (*mask.shape, 3) or frame.units != "unit_direction":
            raise ValueError("Native field does not match the selected support")
        active = field[mask]
        if not np.isfinite(active).all() or np.any(abs(np.linalg.norm(active, axis=-1) - 1) > .05):
            raise ValueError("Invalid active unit magnetization")
        if first is None:
            first, reference = active.copy(), np.zeros_like(field)
            reference[mask] = first
        delta = active - first
        if dft_sum is not None and i < dft_n:
            dft_sum += delta * np.exp(-1j * phase[i])
            dft_delta_sum += delta
            dft_sq += float(np.sum(delta * delta))
        qty += q[i, :, None, None] * delta[None, :, :]
        total_sq += float(np.sum(delta * delta))
        row, good = sample_component(field, geometry)
        values.append(row)
        valid.append(good)
        count += 1
    if count != len(times) or reference is None:
        raise ValueError("Native field count differs from API clock")
    coeff = np.linalg.solve(r, qty.reshape(3, -1)).reshape(qty.shape)
    residual = max(0., total_sq - float(np.sum(qty * qty)))
    # q[:, 0] is the normalized constant vector, so its squared
    # coefficient already equals the energy of the fitted mean.
    mean_term = np.sum(qty[0]**2)
    dynamic = max(0., total_sq - float(mean_term))
    if dynamic <= 1e-14 * mask.sum() * len(times):
        raise ValueError("Insufficient independent dynamic signal")
    complex_field = np.zeros_like(reference, dtype=complex)
    complex_field[mask] = coeff[1] - 1j * coeff[2]
    explained = max(0., 1 - residual / dynamic)
    if dft_report is not None:
        dft_dynamic = max(0., dft_sq - float(np.sum(dft_delta_sum**2)) / dft_n)
        if dft_dynamic <= 0:
            raise ValueError("No dynamic signal for independent DFT")
        dft_report.update({"frequency_hz": frequency_hz, "sample_count": dft_n,
                           "bin_index": round(dft_cycles),
                           "dynamic_power_fraction": float(2 * np.sum(abs(dft_sum)**2) / (dft_n * dft_dynamic))})
    if require_qualified and explained < 0.5:
        raise ValueError(f"Independent harmonic fit explains only {explained:.6g} of dynamic signal; "
                         "recorded mode is unqualified")
    return (np.asarray(values), np.asarray(valid), reference, mask, complex_field,
            math.sqrt(float(np.sum(abs(complex_field[mask])**2)) / int(mask.sum())),
            explained)


def close_array(actual, expected, label, *, atol=1e-14, rtol=1e-8):
    actual, expected = np.asarray(actual), np.asarray(expected)
    if actual.shape != expected.shape or not np.allclose(actual, expected, atol=atol, rtol=rtol):
        raise ValueError(f"{label} differs from independent calculation")


def validate_manifest(result, digest, op):
    m = result["manifest"]
    if (m.get("operation") != op or m["source"].get("content_sha256") != digest
            or m["source"].get("stage_id") != "propagate" or not m["completeness"].get("is_complete")
            or m["support"].get("object_id") != "waveguide" or m["support"].get("plane") != "xy"
            or m["support"].get("discretization") != "fdm"):
        raise ValueError(f"{op}: source, support or completeness mismatch")
    p = m["provenance"]
    lane = p["resolved_execution"]
    if (lane.get("backend"), lane.get("device"), lane.get("precision"), lane.get("mode")) != (
            "fdm", "gpu", "double", "strict") or lane.get("lossy_fallback_used") is not False:
        raise ValueError(f"{op}: no strict FDM GPU execution provenance")
    if p.get("resolved_analysis_device") != "cpu":
        raise ValueError(f"{op}: expected CPU analysis")
    return m


def fetch_profile_block(api, result_id, descriptor, block_id, shape):
    """Fetch only a named, bounded, dimension-checked profile block."""
    if (descriptor.get("block_id") != block_id or descriptor.get("kind") != block_id
            or descriptor.get("shape") != list(shape)):
        raise ValueError(f"Unexpected profile descriptor for {block_id}")
    length = 48 + 8 * len(shape) + 8 * math.prod(shape)
    if length > MAX_BLOCK or descriptor.get("byte_length") != length:
        raise ValueError("Profile block exceeds transfer budget or has invalid length")
    path = RESULTS + quote(result_id, safe="") + "/blocks/" + quote(block_id, safe="")
    headers = {"Accept": "application/octet-stream", "Cache-Control": "no-store"}
    if api.scope:
        headers["x-fullmag-session-scope"] = api.scope
    with api.opener.open(Request(api.base + path, headers=headers), timeout=30) as response:
        blob = response.read(MAX_BLOCK + 1)
        received_headers = response.headers
    return decode_block(blob, received_headers, descriptor, block_id, "1")


def validate_mode_profiles(api, manifest, offline, convention, rms):
    """Compare API FMTB profiles to the independently fitted field's classification.

    Values outside the tangent projection's coverage are not measurements. Radial
    values are compared only on rings accepted by the classifier.
    """
    meta = manifest.get("summary", {}).get("mode_profiles")
    if not isinstance(meta, dict) or meta.get("schema") != "recorded_mode_profiles.v1":
        raise ValueError("Missing or unsupported recorded mode profiles")
    if (meta.get("phasor_convention") != convention or meta.get("projection") != "tangent_psi"
            or meta.get("polar_columns") != ["psi_real", "psi_imag", "vector_amplitude"]
            or meta.get("chirality_available") is not False
            or not math.isclose(meta.get("min_ring_coverage", -1), 0.75, rel_tol=0, abs_tol=1e-12)):
        raise ValueError("Profile convention, projection or coverage threshold differs")
    if len(offline.modes) != 1:
        raise ValueError("Expected one independently classified mode")
    mode = offline.modes[0]
    polar, radial = mode.polar_map, mode.radial_profile
    if polar is None or radial is None:
        raise ValueError("Independent classifier did not produce profiles")
    close_array(meta.get("center_xy_m"), offline.texture_invariants.center_xy_m,
                "Profile center", atol=1e-20)
    close_array(meta.get("r_m"), polar.r_m, "Profile radial axis", atol=1e-20)
    close_array(meta.get("phi_rad"), polar.varphi_rad, "Profile angular axis", atol=1e-13)
    entries = meta.get("modes")
    if not isinstance(entries, list) or len(entries) != 1 or not isinstance(entries[0], dict):
        raise ValueError("Unexpected profile mode count")
    entry = entries[0]
    if (entry.get("mode_id") != mode.mode_id or type(entry.get("radial_m")) is not int
            or entry["radial_m"] != mode.m or meta.get("coverage_block") != "mode_profile_coverage"
            or entry.get("polar_block") != "mode_profile_0_polar"
            or entry.get("radial_block") != "mode_profile_0_radial"):
        raise ValueError("Profile mode identity or angular index differs")
    descriptors = manifest.get("blocks", [])
    by_id = {d["block_id"]: d for d in descriptors}
    if len(by_id) != len(descriptors):
        raise ValueError("Duplicate profile block descriptor")
    nphi, nr = np.asarray(polar.coverage_mask).shape
    specs = [("mode_profile_coverage", (nphi, nr)),
             ("mode_profile_0_polar", (nphi, nr, 3)),
             ("mode_profile_0_radial", (nr, 2))]
    if sum(48 + 8 * len(shape) + 8 * math.prod(shape) for _, shape in specs) > MAX_TOTAL:
        raise ValueError("Profile transfer exceeds total budget")
    arrays = {}
    for block_id, shape in specs:
        if block_id not in by_id:
            raise ValueError(f"Missing profile block {block_id}")
        arrays[block_id] = fetch_profile_block(api, manifest["result_id"], by_id[block_id], block_id, shape)
    coverage = arrays["mode_profile_coverage"]
    expected_mask = np.asarray(polar.coverage_mask, dtype=bool)
    close_array(coverage, expected_mask.astype(float), "Profile coverage", atol=0, rtol=0)
    if not expected_mask.any():
        raise ValueError("No covered polar samples")
    expected_psi = np.asarray(polar.psi_complex)
    expected_radial = np.asarray(radial.re) + 1j * np.asarray(radial.im)
    # The classifier internally uses the canonical +i convention. The wire
    # representation is converted back to the requested playback convention.
    if convention == "exp_minus_i_omega_t":
        expected_psi, expected_radial = expected_psi.conjugate(), expected_radial.conjugate()
    values = arrays["mode_profile_0_polar"]
    observed_psi = values[..., 0] + 1j * values[..., 1]
    observed_radial = arrays["mode_profile_0_radial"][:, 0] + 1j * arrays["mode_profile_0_radial"][:, 1]
    accepted_rings = expected_mask.mean(axis=0) >= meta["min_ring_coverage"]
    if not accepted_rings.any():
        raise ValueError("No adequately covered radial rings")
    # Use the independent RMS to scale the absolute floor for weak signals.
    atol = max(1e-14, float(rms) * 1e-8)
    close_array(observed_psi[expected_mask], expected_psi[expected_mask], "Polar complex profile",
                atol=atol, rtol=1e-6)
    close_array(values[..., 2][expected_mask], np.asarray(polar.amplitude)[expected_mask],
                "Polar vector amplitude", atol=atol, rtol=1e-6)
    close_array(observed_radial[accepted_rings], expected_radial[accepted_rings],
                "Radial complex profile", atol=atol, rtol=1e-6)
    return {"schema": meta["schema"], "mode_id": mode.mode_id, "radial_m": mode.m,
            "polar_shape": [nphi, nr], "covered_samples": int(expected_mask.sum()),
            "accepted_rings": int(accepted_rings.sum()), "absolute_tolerance": atol,
            "relative_tolerance": 1e-6,
            "max_polar_psi_error": float(np.max(abs(observed_psi[expected_mask] - expected_psi[expected_mask]))),
            "max_radial_error": float(np.max(abs(observed_radial[accepted_rings] - expected_radial[accepted_rings]))),
            "block_sha256": {block_id: by_id[block_id]["sha256"] for block_id, _ in specs}}


def validate_classification(manifest, track, frame, meta_source_id, rms, explained, field,
                            reference, mask, support, convention):
    from fullmag.analysis.topological_modes import (
        TopologicalModeConfig, TopologicalModeInput, classify_topological_modes,
    )

    meta = manifest["summary"]["recorded_modes"]
    if (meta.get("source_kind") != "phase_reconstruction" or meta.get("source_id") != meta_source_id
            or meta.get("equilibrium_frame_index") != 0 or meta.get("equilibrium_frame_id") != frame["frame_id"]
            or meta.get("sample_count") != FRAME_COUNT or meta.get("phasor_convention") != convention
            or meta.get("reference_is_verified_equilibrium") is not False
            or meta.get("normalization") != "dimensionless_unit_m_peak_phasor"
            or meta.get("periodic_axes") != list(support.periodic_axes)):
        raise ValueError("Recorded-mode provenance differs from the selected source or frame")
    modes = meta.get("modes", [])
    if len(modes) != 1 or modes[0].get("mode_id") != "recorded_0" or modes[0].get("frequency_hz") != FIT_FREQUENCY_HZ:
        raise ValueError("Unexpected recorded mode")
    if not math.isclose(modes[0]["phasor_rms"], rms, rel_tol=1e-7, abs_tol=1e-13):
        raise ValueError("Independent phasor RMS differs")
    if not math.isclose(meta["explained_dynamic_fraction"], explained, rel_tol=1e-7, abs_tol=1e-9):
        raise ValueError("Independent harmonic fit fraction differs")
    cls = manifest["mode_classification"]
    if cls.get("phasor_convention") != convention:
        raise ValueError("Classifier phasor convention differs")
    center = frame["wrapped_m"]
    inv = cls["texture_invariants"]
    close_array(inv["center_xy_m"], center, "Tracked core center", atol=1e-19)
    nx, ny = support.grid_shape_uv
    dx, dy = support.cell_size_uv_m
    x0 = float(np.dot(support.origin_m, support.u_axis))
    y0 = float(np.dot(support.origin_m, support.v_axis))
    x, y = x0 + (np.arange(nx) + .5)*dx, y0 + (np.arange(ny) + .5)*dy
    cfg = TopologicalModeConfig(center_xy_m=tuple(center), phasor_convention=convention)
    offline = classify_topological_modes(
        [TopologicalModeInput("recorded_0", FIT_FREQUENCY_HZ, field, "phase_reconstruction")],
        equilibrium=reference, x_coords_m=x, y_coords_m=y, active_mask=mask, config=cfg)
    if len(cls["modes"]) != 1 or len(offline.modes) != 1:
        raise ValueError("Unexpected classified mode count")
    observed, expected = cls["modes"][0], offline.modes[0]
    for name in ("mode_id", "source_kind", "m", "m_lab_plus", "m_lab_minus", "n_r", "rotary_sense",
                 "classification_status"):
        if observed.get(name) != getattr(expected, name):
            raise ValueError(f"Independent phasor classification differs for {name}")
    for name in ("purity", "rotary_asymmetry"):
        if not math.isclose(observed[name], getattr(expected, name), rel_tol=1e-6, abs_tol=1e-8):
            raise ValueError(f"Independent phasor classification differs for {name}")
    return offline


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--local-root", type=Path, required=True, help="Host directory w4.zarr")
    parser.add_argument("--server-root", type=Path, required=True, help="Same w4.zarr visible to the API")
    parser.add_argument("--source-relative", help="Optional assertion of the activated relative store path")
    parser.add_argument("--activation-dir", type=Path, help="Defaults to the sibling activations directory")
    parser.add_argument("--track-id")
    parser.add_argument("--segment-id")
    parser.add_argument("--timeout", type=int, default=900, help="Timeout per analysis job in seconds")
    parser.add_argument("--evidence", type=Path, required=True, help="New host JSON evidence file")
    args = parser.parse_args()
    if args.timeout <= 0 or args.evidence.exists() or not args.server_root.is_absolute() or ".." in args.server_root.parts:
        parser.error("Use a positive timeout, a new evidence file and an absolute server root without '..'")
    from fullmag.analysis.textures.sources import open_texture_source, execution_provenance_from_meta

    local_root = args.local_root.resolve(strict=True)
    local, activation = resolve_source(args.local_root, args.activation_dir or local_root.parent / "activations",
                                       args.source_relative)
    server = args.server_root / local.relative_to(local_root)
    digest = fingerprint(local)
    stream = open_texture_source(local, stage_id="propagate", object_id="waveguide", plane="xy")
    support = stream.support
    evidence = stream.source.manifest_meta
    lane = execution_provenance_from_meta(evidence).get("resolved_execution", {})
    native = evidence.get("fdm_support", {})
    if ((lane.get("backend"), lane.get("device"), lane.get("precision"), lane.get("mode")) !=
            ("fdm", "gpu", "double", "strict") or lane.get("lossy_fallback_used") is not False
            or evidence.get("source_execution_provenance", {}).get("execution_engine") not in ("cuda_fdm", "fdm_cuda")
            or native.get("object_id") != "waveguide"
            or any(native.get(k) != "source" for k in ("ownership", "mask", "periodicity"))):
        raise ValueError("Source lacks strict GPU execution or native support evidence")
    if stream.frame_count != FRAME_COUNT:
        raise ValueError(f"Expected {FRAME_COUNT} saved frames, got {stream.frame_count}")
    api = API(args.port)
    session = api.identity()
    api.bind(session)
    base = {"source": {"kind": "artifact_path", "path": str(server), "stage_id": "propagate"},
            "object_id": "waveguide", "analysis_device": "cpu",
            "support": {"plane": "xy", "slice_mode": "midplane"}}
    track_result = run_job(api, session, {**base, "operation": "track", "parameters": {"config": {"max_cores": 8}}},
                           args.timeout)
    tm = validate_manifest(track_result, digest, "track")
    tracks, samples = all_samples(api, tm["result_id"])
    # The authoritative time axis is fetched from the map after selecting a track.
    if not tracks or not samples:
        raise ValueError("No tracked texture was returned")
    candidate_times = [i * DT_S for i in range(FRAME_COUNT)]
    tid, sid, rows = select_track(tracks, samples, candidate_times, args.track_id, args.segment_id)
    selection = {"track_id": tid, "segment_id": sid}
    map_result = run_job(api, session, {**base, "operation": "waveguide",
                         "parameters": {"config": {"max_cores": 8}, "waveguide": GUIDE,
                                        "waveguide_map": MAP, **selection}}, args.timeout)
    mm = validate_manifest(map_result, digest, "waveguide")
    if mm["summary"].get("selected_track_id") != tid:
        raise ValueError("Waveguide selected a different track")
    meta, blocks = fetch_blocks(api, mm)
    times, positions, frequencies = (blocks[k] for k in ("times_block_id", "s_block_id", "frequencies_block_id"))
    close_array(times, candidate_times, "Physical time axis", atol=1e-22)
    close_array(positions, np.linspace(*MAP["s_range_m"], MAP["s_samples"]), "Position axis", atol=1e-20)
    measured, valid, reference, mask, drive_field, drive_rms, drive_explained = independent_fields(
        stream, times, positions, frequency_hz=FREQUENCY_HZ, require_qualified=False)
    if drive_explained >= 0.5:
        raise ValueError("W4 drive-frequency negative control unexpectedly qualifies")
    dft = {}
    _, _, _, _, field, rms, explained = independent_fields(
        stream, times, positions, frequency_hz=FIT_FREQUENCY_HZ, dft_report=dft)
    if not math.isclose(dft["dynamic_power_fraction"], explained, rel_tol=0.02, abs_tol=0.005):
        raise ValueError("Dominant-component DFT and harmonic fit disagree")
    if not np.any(valid[0]):
        raise ValueError("No valid native waveguide sections")
    valid &= valid[0].copy()[None, :]
    measured -= measured[0].copy()[None, :]
    measured[~valid] = 0.
    close_array(blocks["map_block_id"], measured, "s–t map")
    close_array(blocks["map_valid_block_id"], valid.astype(float), "s–t mask", atol=0, rtol=0)
    freq, spectra, spec_valid, windows = map_spectra(times, measured, valid, MAP["window_samples"], MAP["hop_samples"])
    close_array(frequencies, freq, "Frequency axis", atol=1e-3)
    close_array(blocks["spectra_block_id"], spectra, "Local spectra", atol=1e-18, rtol=1e-7)
    close_array(blocks["spectra_valid_block_id"], spec_valid, "Spectral mask", atol=0, rtol=0)
    if len(meta["windows"]) != len(windows):
        raise ValueError("Window count differs")
    for a, b in zip(meta["windows"], windows):
        if (a["start_index"] != b["start_index"] or a["end_index_exclusive"] != b["end_index_exclusive"]
                or not math.isclose(a["center_time_s"], b["center_time_s"], rel_tol=1e-8, abs_tol=1e-22)):
            raise ValueError("Window identity differs")
    classified = {}
    for convention in ("exp_plus_i_omega_t", "exp_minus_i_omega_t"):
        result = run_job(api, session, {**base, "operation": "classify_modes", "phasor_convention": convention,
                          "parameters": {"config": {"max_cores": 8}, **selection, "frame_id": rows[0]["frame_id"],
                                         "recorded_modes": {"frequencies_hz": [FIT_FREQUENCY_HZ],
                                                            "equilibrium_frame_index": 0}}}, args.timeout)
        cm = validate_manifest(result, digest, "classify_modes")
        complex_field = field if convention == "exp_plus_i_omega_t" else field.conjugate()
        offline = validate_classification(cm, selection, rows[0], meta["source_id"], rms, explained, complex_field,
                                          reference, mask, support, convention)
        profiles = validate_mode_profiles(api, cm, offline, convention, rms)
        classified[convention] = {"result_id": cm["result_id"], "mode": cm["mode_classification"]["modes"][0],
                                  "recorded_modes": cm["summary"]["recorded_modes"], "profiles": profiles}
    if api.identity() != session or fingerprint(local) != digest:
        raise ValueError("Session or source changed during verification")
    report = {"schema": "fullmag.waveguide_w4_e2e.v1", "session": session, "source_sha256": digest,
              "server_source": str(server), "stage_id": "propagate", "activation": activation, "track_result_id": tm["result_id"],
              "waveguide_result_id": mm["result_id"], "selection": selection,
              "equilibrium_frame_id": rows[0]["frame_id"], "frames": len(rows),
              "drive_frequency_hz": FREQUENCY_HZ,
              "drive_fit": {"phasor_rms": drive_rms, "explained_dynamic_fraction": drive_explained,
                            "qualified": False},
              "fit_frequency_hz": FIT_FREQUENCY_HZ, "fit_dft": dft,
              "phasor_rms": rms, "explained_dynamic_fraction": explained,
              "map_shape": list(measured.shape), "spectra_shape": list(spectra.shape),
              "valid_sections": int(valid.sum()), "classification": classified,
              "limits": ["The selected reference frame is not proven to be an equilibrium.",
                         "Classification uses the shared classifier on independently fitted fields.",
                         "No eigenmode, force, direction or W2 control comparison is established."]}
    with args.evidence.open("x", encoding="utf-8") as out:
        json.dump(report, out, indent=2, allow_nan=False)
        out.write("\n")
    print(f"Verified W4 map and 7.5 GHz profiles in both phasor conventions. Evidence: {args.evidence}")


if __name__ == "__main__":
    main()
