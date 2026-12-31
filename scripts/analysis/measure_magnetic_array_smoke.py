#!/usr/bin/env python3
"""Measure saved FDM fields from a prepared magnetic-array smoke run.

The optional live inputs must be exported fullmag magnetic-texture results.
Only equal physical timestamps are compared. No equilibrium or convergence
claim is made from the short run.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
import sys
from typing import Any

import numpy as np
from scipy.optimize import linear_sum_assignment

from prepare_magnetic_array_smoke import CASES
from fullmag.analysis.textures import (
    LatticeAnalysisConfig, TextureConfigV1, analyze_lattice, analyze_vortex_array,
    open_texture_source, open_textures, track_textures,
)
from fullmag.analysis.textures.periodic import PeriodicDomain2D


def resolve_store(path: Path, stage_id: str | None = None) -> Path:
    """Resolve the actual Zarr store inside the run directory without guessing."""
    path = path.resolve()
    if not path.exists():
        raise FileNotFoundError(path)
    if path.is_file() and path.name.endswith(".zarr.zip"):
        return path
    runs = [d for d in path.glob("run-live-*") if d.is_dir()]
    if runs:
        if len(runs) != 1 or runs[0].is_symlink():
            raise ValueError(f"Expected one physical run under {path}")
        path = runs[0]
    nested = list(path.glob("*-attempt-*/main.zarr"))
    if nested:
        if stage_id is None:
            raise ValueError("A multi-stage result requires an explicit stage")
        selected = []
        for candidate in nested:
            candidate.resolve().relative_to(path)
            for manifest in candidate.glob("stages/*/manifest.json"):
                info = json.loads(manifest.read_bytes())
                if info.get("stage_id") == stage_id and info.get("complete") is True:
                    selected.append(candidate)
        if len(selected) != 1:
            raise ValueError(f"Expected one complete {stage_id} stage under {path}, got {len(selected)}")
        return selected[0]
    if (path / ".zgroup").is_file() or (path / "zarr.json").is_file():
        return path
    candidates = sorted(p for p in path.glob("*.zarr") if (p / ".zgroup").is_file() or (p / "zarr.json").is_file())
    if len(candidates) != 1:
        raise ValueError(f"Expected one Zarr store in {path}, found {len(candidates)}")
    return candidates[0]


def _geometry(stream: Any, case: dict) -> tuple[np.ndarray, np.ndarray]:
    support = stream.support
    if support.discretization != "fdm" or support.plane != "xy" or support.grid_shape_uv is None:
        raise ValueError("Smoke measurements require an XY FDM plane")
    nu, nv = support.grid_shape_uv
    du, dv = support.cell_size_uv_m
    size = np.asarray([nu * du, nv * dv])
    expected = np.asarray(case["size_xy_m"])
    if not np.allclose(size, expected, rtol=1e-5, atol=1e-15):
        raise ValueError(f"Grid extent {size.tolist()} differs from authored extent {expected.tolist()}")
    origin = np.asarray(support.origin_m[:2])
    if not np.allclose(origin, -expected / 2, rtol=1e-5, atol=1e-15):
        raise ValueError("Saved grid origin differs from the centered authored universe")
    x = origin[0] + (np.arange(nu) + 0.5) * du
    y = origin[1] + (np.arange(nv) + 0.5) * dv
    return np.meshgrid(x, y)


def _options(case: dict, object_id: str, stage: str) -> dict:
    options = {"stage_id": stage, "plane": "xy", "object_id": object_id}
    if case["periodic"]:
        # Let the native FDM reader derive periods from the certified grid.
        # Authored extents can differ by an ulp from cell_count * cell_size.
        options["periodic_axes"] = (True, True)
    return options


def open_object(store: Path, case: dict, object_id: str, stage: str, *, layer: int | None = None):
    options = _options(case, object_id, stage)
    if layer is not None:
        options["layer"] = layer
    stream = open_texture_source(store, **options)
    x, y = _geometry(stream, case)
    disk = case["objects"][object_id]
    disks = list(case["disk_centers_m"].values()) if "disk_centers_m" in case else ([disk] if disk is not None else [])
    if disks:
        # The native mask is authoritative. Check it against the authored disks
        # without replacing certified cell ownership with an analytic approximation.
        mask = stream.support.active_mask
        if mask is None or mask.shape != x.shape:
            raise ValueError(f"Missing native FDM object mask for {object_id}")
        margin = 1.5 * max(stream.support.cell_size_uv_m)
        for cx, cy, radius in disks:
            interior = (x - cx)**2 + (y - cy)**2 < max(0.0, radius - margin)**2
            if not np.any(interior) or not np.all(mask[interior]):
                raise ValueError(f"Native object mask does not cover an authored disk for {object_id}")
    return stream


def settle_diagnostic(stream, threshold_rad: float) -> dict:
    previous = last = None
    count = 0
    for frame in stream:
        previous, last = last, frame
        count += 1
    if previous is None or last is None:
        return {"status": "insufficient_samples", "frame_count": count, "equilibrium_verified": False}
    a, b = np.asarray(previous.magnetization), np.asarray(last.magnetization)
    if a.shape != b.shape or previous.time_kind != "physical_s" or last.time_kind != "physical_s":
        raise ValueError("Settling diagnostic requires equal grids and physical timestamps")
    if previous.source_time_s is None or last.source_time_s is None or last.source_time_s <= previous.source_time_s:
        raise ValueError("Settling diagnostic requires increasing physical timestamps")
    active = np.ones(a.shape[:-1], dtype=bool) if stream.support.active_mask is None else stream.support.active_mask
    na, nb = np.linalg.norm(a, axis=-1), np.linalg.norm(b, axis=-1)
    valid = active & np.isfinite(na) & np.isfinite(nb) & (na > 1e-12) & (nb > 1e-12)
    if not np.any(valid):
        return {"status": "no_valid_cells", "frame_count": count, "equilibrium_verified": False}
    dot = np.einsum("...i,...i->...", a[valid], b[valid]) / (na[valid] * nb[valid])
    angles = np.arccos(np.clip(dot, -1.0, 1.0))
    rms = float(np.sqrt(np.mean(angles**2)))
    return {"status": "measured", "frame_count": count, "dt_s": last.source_time_s - previous.source_time_s,
            "rms_angle_rad": rms, "max_angle_rad": float(np.max(angles)),
            "invalid_active_cells": int(np.sum(active & ~valid)), "threshold_rad": threshold_rad,
            "below_threshold": bool(rms <= threshold_rad and np.all(valid[active])),
            "equilibrium_verified": False}


def _frame_rows(result) -> list[dict]:
    rows = []
    for frame in result.frame_summaries:
        detections = result.detections_for_frame(frame.frame_id)
        rows.append({"sequence": frame.sequence, "time_s": frame.time_s, "time_kind": frame.time_kind,
                     "q_total": frame.q_total, "q_unassigned_residual": frame.q_unassigned_residual,
                     "core_count": len([d for d in detections if d.center_m is not None]),
                     "quality": frame.quality,
                     "cores": [{"id": d.detection_id, "object_id": d.object_id, "center_m": d.center_m,
                                "q_local": d.q_local, "polarity": d.polarity, "winding": d.winding,
                                "circulation": d.circulation, "quality": d.quality}
                               for d in detections if d.center_m is not None]})
    return rows


def _reference_vacancies(detections, case: dict) -> dict:
    """Match measured sites to the authored rectangular periodic reference lattice."""
    refs = np.asarray(case["reference_sites_m"], dtype=float)
    points = np.asarray([d.center_m for d in detections], dtype=float).reshape(-1, 2)
    periods = np.asarray(case["size_xy_m"], dtype=float)
    # This reference is an orthogonal periodic cell. Match across both seams.
    delta = points[None, :, :] - refs[:, None, :]
    delta -= np.rint(delta / periods) * periods
    distances = np.linalg.norm(delta, axis=2)
    gate = 0.45 * case["lattice_constant_m"]
    if points.size:
        rows, cols = linear_sum_assignment(np.where(distances <= gate, distances, 10 * gate))
        matches = [(int(i), int(j)) for i, j in zip(rows, cols) if distances[i, j] <= gate]
    else:
        matches = []
    occupied = {i for i, _ in matches}
    vacancies = [i for i in range(len(refs)) if i not in occupied]
    expected = np.asarray(case["expected_vacancy_m"], dtype=float)
    expected_delta = refs - expected
    expected_delta -= np.rint(expected_delta / periods) * periods
    expected_index = int(np.argmin(np.linalg.norm(expected_delta, axis=1)))
    unmatched = len(points) - len(matches)
    return {
        "method": "periodic_reference_site_assignment",
        "assignment_gate_m": gate,
        "matched_sites": len(matches), "unmatched_detections": unmatched,
        "unoccupied_reference_sites_m": refs[vacancies].tolist(),
        "expected_vacancy_m": expected.tolist(),
        "expected_vacancy_observed": bool(
            unmatched == 0 and len(vacancies) == 1 and expected_index in vacancies
        ),
    }


def _ordering(detections, case: dict) -> dict:
    if case["family"] == "vortex":
        if len(detections) < 3:
            return {"status": "insufficient_sites"}
        if any(d.polarity not in (-1, 1) or d.circulation not in (-1, 1) for d in detections):
            return {"status": "missing_vortex_signs"}
        if "disk_centers_m" in case:
            sites = list(case["disk_centers_m"].items())
            if len(detections) != len(sites):
                return {"status": "core_count_mismatch", "expected": len(sites), "observed": len(detections)}
            centers = np.asarray([point[:2] for _, point in sites])
            measured = np.asarray([d.center_m for d in detections])
            distances = np.linalg.norm(measured[:, None, :] - centers[None, :, :], axis=2)
            ii, jj = linear_sum_assignment(distances)
            if any(distances[i, j] > sites[j][1][2] for i, j in zip(ii, jj)):
                return {"status": "core_outside_disk"}
            ordered = sorted(zip(ii, jj), key=lambda pair: pair[1])
            detections = [detections[i] for i, _ in ordered]
            site_ids = [sites[j][0] for _, j in ordered]
            disk_positions = [sites[j][1][:2] for _, j in ordered]
            radius = [sites[j][1][2] for _, j in ordered]
        else:
            centers = {key: value[:2] for key, value in case["objects"].items()}
            if any(d.object_id not in centers for d in detections):
                return {"status": "unknown_disk_object"}
            site_ids = [d.object_id for d in detections]
            disk_positions = [centers[key] for key in site_ids]
            radius = [case["objects"][key][2] for key in site_ids]
        array = analyze_vortex_array(detections, disk_centers_m=disk_positions,
                                     disk_radius_m=radius, expected_symmetry="square")
        return {"status": "measured", "disk_count": len(array.disk_ids), "disk_ids": site_ids,
                "disk_spacing_m": array.disk_lattice.lattice_constant_median_m,
                "core_displacements_m": array.core_displacements_m.tolist(),
                "polarities": array.polarities.tolist(), "circulations": array.circulations.tolist(),
                "neighbor_polarity_correlation": array.nearest_neighbor_polarity_correlation}
    if case["symmetry"] is None or len(detections) < 3:
        return {"status": "insufficient_sites" if case["symmetry"] else "not_applicable"}
    lx, ly = case["size_xy_m"]
    config = LatticeAnalysisConfig(expected_symmetry=case["symmetry"],
                                   periodic_axes=(case["periodic"], case["periodic"]),
                                   period_vectors_m=((lx, 0.0), (0.0, ly)) if case["periodic"] else None)
    lattice = analyze_lattice(detections, config=config)
    vacancy = (_reference_vacancies(detections, case) if "reference_sites_m" in case else None)
    return {"status": "measured", "resolved_symmetry": lattice.resolved_symmetry,
            "site_count": len(detections), "count_matches_expected": len(detections) == case["expected_cores"],
            "reference_vacancy": vacancy,
            "psi6_mean_of_modulus": lattice.psi6_mean_of_modulus,
            "median_spacing_m": lattice.lattice_constant_median_m,
            "spacing_std_m": lattice.lattice_constant_std_m,
            "psi6_modulus_of_mean": lattice.psi6_modulus_of_mean,
            "psi4_modulus_of_mean": lattice.psi4_modulus_of_mean,
            "coordination_numbers": lattice.coordination_numbers.tolist(),
            "defect_pair_count": len(lattice.dislocation_pairs_5_7)}


def _distance_matrix(support, a, b) -> np.ndarray:
    """Distances on the authored periodic domain, including across seams."""
    domain = PeriodicDomain2D.from_support(support)
    return np.asarray([[domain.minimum_image_displacement(x, y).distance_m for y in b] for x in a])


def compare_live(result, live, tolerance_m: float) -> dict:
    """Compare only matched physical times and one-to-one centers."""
    offline = {f.time_s: f for f in result.frame_summaries if f.time_kind == "physical_s" and f.time_s is not None}
    live_frames = [f for f in live.frame_summaries if f.time_kind == "physical_s" and f.time_s is not None]
    matched, missing, ambiguous, errors = 0, 0, 0, []
    used = set()
    for lf in live_frames:
        candidates = [t for t in offline if math.isclose(t, lf.time_s, rel_tol=1e-9, abs_tol=1e-18)]
        if len(candidates) != 1 or candidates[0] in used:
            missing += 1
            continue
        t = candidates[0]
        used.add(t)
        matched += 1
        a = [d for d in result.detections_for_frame(offline[t].frame_id) if d.center_m is not None]
        b = [d for d in live.detections_for_frame(lf.frame_id) if d.center_m is not None]
        if len(a) != len(b):
            ambiguous += 1
        if a and b:
            distances = _distance_matrix(result.support, [d.center_m for d in a], [d.center_m for d in b])
            i, j = linear_sum_assignment(distances)
            for x, y in zip(i, j):
                if distances[x, y] > tolerance_m:
                    ambiguous += 1
                else:
                    errors.append(float(distances[x, y]))
    return {"matched_times": matched, "live_times_without_saved_match": missing,
            "saved_times_without_live_match": len(offline) - len(used),
            "count_or_association_disagreements": ambiguous, "matched_centers": len(errors),
            "max_center_difference_m": max(errors) if errors else None}


def evidence_layer(evidence: dict, object_id: str) -> int:
    """Require a single explicit FDM layer across the retained frames."""
    frames = evidence.get("frames")
    if not isinstance(frames, list) or not frames:
        raise ValueError("Live evidence must contain a nonempty frames list")
    layers = set()
    for frame in frames:
        support = frame.get("support") or {}
        layer = support.get("layer_index")
        if (support.get("object_id") != object_id or support.get("discretization") != "fdm"
                or support.get("plane") != "xy" or isinstance(layer, bool)
                or not isinstance(layer, int) or layer < 0):
            raise ValueError("Live evidence requires an explicit XY FDM layer for the target object")
        layers.add(layer)
    if len(layers) != 1:
        raise ValueError("Live evidence changes FDM layer")
    return layers.pop()


def validate_evidence_support(evidence: dict, support: Any) -> None:
    """Reject comparisons across different physical planes or grid geometries."""
    for frame in evidence["frames"]:
        live = frame["support"]
        pairs = (("origin_m", support.origin_m), ("cell_size_m", support.cell_size_uv_m),
                 ("slice_coordinate_m", support.slice_coordinate_m),
                 ("u_axis", support.u_axis), ("v_axis", support.v_axis), ("normal", support.normal_axis))
        for key, expected in pairs:
            if key not in live or not np.allclose(live[key], expected, rtol=1e-10, atol=1e-18):
                raise ValueError(f"Live and archived support differ in {key}")
        axes = live.get("periodic_axes")
        if not isinstance(axes, list) or len(axes) not in (2, 3) or tuple(axes[:2]) != support.periodic_axes:
            raise ValueError("Live and archived periodic axes differ")
        if live.get("roi_bounds_m") != (list(support.roi_bounds_uv_m) if support.roi_bounds_uv_m else None):
            raise ValueError("Live and archived ROI differ")


def monitor_analysis_config(evidence: dict, object_id: str, stage_id: str,
                            monitor_source: Path | None) -> tuple[TextureConfigV1, str]:
    """Resolve the same monitor configuration used by live analysis, without executing DSL."""
    monitor = evidence.get("monitor") or {}
    if monitor.get("object_id") != object_id or monitor.get("stage_id") != stage_id:
        raise ValueError("Live monitor object or stage does not match the archive")
    monitor_id = monitor.get("monitor_id")
    if not isinstance(monitor_id, str) or not monitor_id:
        raise ValueError("Live evidence lacks a monitor identity")
    if monitor_source is None:
        raw = monitor.get("config")
        if not isinstance(raw, dict):
            raise ValueError("Live evidence lacks monitor configuration; supply --monitor-source")
        source = "retained_monitor_config"
    else:
        from export_magnetic_texture_project import monitor_declarations
        source_bytes = monitor_source.read_bytes()
        digest = monitor.get("source_sha256")
        if digest is not None and digest != hashlib.sha256(source_bytes).hexdigest():
            raise ValueError("Monitor source does not match the recorded script digest")
        matches = [d for d in monitor_declarations(source_bytes)
                   if d.get("monitor_id") == monitor_id]
        if len(matches) != 1:
            raise ValueError("Monitor source must declare exactly one matching monitor ID")
        declaration = matches[0]
        support = declaration.get("support") or {}
        declared_object = declaration.get("object_id") or support.get("object_id")
        if declared_object != object_id or declaration.get("stage_id") != stage_id:
            raise ValueError("Declared monitor object or stage does not match live evidence")
        declared_support = {k: v for k, v in support.items() if k != "object_id"}
        live_support = monitor.get("support") or {}
        if any(live_support.get(k) != v for k, v in declared_support.items()):
            raise ValueError("Declared monitor support does not match live evidence")
        raw = declaration.get("config")
        if not isinstance(raw, dict):
            raise ValueError("Monitor source must declare an explicit configuration")
        if "config" in monitor and monitor["config"] != raw:
            raise ValueError("Monitor source differs from the retained configuration")
        source = str(monitor_source)
    # Fill DSL defaults exactly as the monitor does before converting to the worker config.
    from fullmag.model.texture_monitor import TextureMonitorConfig
    config_data = TextureMonitorConfig.from_ir(raw).to_ir()
    family = monitor.get("texture_family")
    if not isinstance(family, str) or config_data.get("texture_family") != family:
        raise ValueError("Declared texture family does not match live evidence")
    config_data["texture_family"] = family
    return TextureConfigV1.from_dict(config_data), source


def compare_evidence(result, evidence: dict, object_id: str, tolerance_m: float) -> dict:
    """Compare native live evidence JSON with saved tracks at shared physical times."""
    frames = evidence.get("frames")
    if not isinstance(frames, list) or not frames:
        raise ValueError("Live evidence must contain a nonempty frames list")
    if evidence.get("monitor", {}).get("object_id") != object_id:
        raise ValueError("Live evidence monitor belongs to another object")
    offline = {f.time_s: [s for s in result.tracks if s.frame_id == f.frame_id and s.wrapped_m is not None]
               for f in result.frame_summaries if f.time_kind == "physical_s" and f.time_s is not None}
    matched, missing, disagreements, switches, center_errors, q_errors = 0, 0, 0, 0, [], []
    used, identities = set(), {}
    previous_sequence = -1
    for frame in frames:
        if frame.get("support", {}).get("object_id") != object_id:
            raise ValueError("Live frame belongs to another object")
        sequence = frame.get("sequence")
        if not isinstance(sequence, int) or sequence <= previous_sequence:
            raise ValueError("Live frame sequences must increase")
        previous_sequence = sequence
        t = frame.get("source_time_s")
        if t is None or not math.isfinite(t):
            raise ValueError("Live frame requires a physical timestamp")
        candidates = [s for s in offline if math.isclose(s, t, rel_tol=1e-9, abs_tol=1e-18)]
        if len(candidates) != 1 or candidates[0] in used:
            missing += 1
            continue
        time = candidates[0]
        used.add(time)
        matched += 1
        a = offline[time]
        b = [s for s in frame.get("track_samples", []) if s.get("wrapped_m") is not None]
        if len(a) != len(b):
            disagreements += 1
        if not a or not b:
            continue
        distances = _distance_matrix(result.support, [s.wrapped_m for s in a], [s["wrapped_m"] for s in b])
        ii, jj = linear_sum_assignment(distances)
        for i, j in zip(ii, jj):
            distance = float(distances[i, j])
            if not math.isfinite(distance) or distance > tolerance_m:
                disagreements += 1
                continue
            center_errors.append(distance)
            aid, bid = a[i].track_id, b[j].get("track_id")
            if bid is None:
                disagreements += 1
            elif bid in identities and identities[bid] != aid:
                switches += 1
            else:
                identities[bid] = aid
            if a[i].q_local is not None and b[j].get("q_local") is not None:
                dq = abs(float(a[i].q_local) - float(b[j]["q_local"]))
                if not math.isfinite(dq):
                    disagreements += 1
                else:
                    q_errors.append(dq)
    return {"matched_times": matched, "live_times_without_saved_match": missing,
            "saved_times_without_live_match": len(offline) - len(used),
            "count_or_association_disagreements": disagreements, "identity_switches": switches,
            "matched_centers": len(center_errors), "max_center_difference_m": max(center_errors, default=None),
            "max_local_q_difference": max(q_errors, default=None)}


def _track_summary(result) -> list[dict]:
    summaries = []
    for track_id in result.track_ids():
        samples = sorted((s for s in result.tracks if s.track_id == track_id and s.detection_id is not None),
                         key=lambda s: s.sequence)
        if not samples:
            continue
        shifts = [s.image_shift for s in samples]
        summaries.append({
            "track_id": track_id, "sample_count": len(samples),
            "first_sequence": samples[0].sequence, "last_sequence": samples[-1].sequence,
            "first_wrapped_m": samples[0].wrapped_m, "last_wrapped_m": samples[-1].wrapped_m,
            "first_unwrapped_m": samples[0].unwrapped_m, "last_unwrapped_m": samples[-1].unwrapped_m,
            "first_image_shift": shifts[0], "last_image_shift": shifts[-1],
            "image_shift_changed": any(a != b for a, b in zip(shifts, shifts[1:])),
            "missing_sequences_between_samples": sum(max(0, b.sequence - a.sequence - 1)
                                                     for a, b in zip(samples, samples[1:])),
        })
    return summaries


def _seam_evidence(result, case: dict) -> dict:
    """Require a continuous physical track with a changed periodic image."""
    physical = {f.sequence for f in result.frame_summaries
                if f.time_kind == "physical_s" and f.time_s is not None}
    tracks = {}
    for sample in result.tracks:
        if (sample.detection_id is None or sample.sequence not in physical or sample.time_s is None
                or sample.wrapped_m is None or sample.unwrapped_m is None):
            continue
        tracks.setdefault((sample.track_id, sample.segment_id), []).append(sample)
    crossings = []
    for (track_id, segment_id), samples in tracks.items():
        samples.sort(key=lambda s: s.sequence)
        for a, b in zip(samples, samples[1:]):
            if b.sequence != a.sequence + 1 or b.time_s <= a.time_s:
                continue
            shift = np.asarray(b.image_shift) - np.asarray(a.image_shift)
            delta = np.asarray(b.unwrapped_m) - np.asarray(a.unwrapped_m)
            if shift[0] and abs(delta[0]) < case["size_xy_m"][0] / 2:
                crossings.append({
                    "track_id": track_id, "segment_id": segment_id,
                    "time_before_s": a.time_s, "time_after_s": b.time_s,
                    "image_shift_delta": shift.tolist(),
                    "unwrapped_displacement_m": delta.tolist(),
                })
    return {"status": "observed" if crossings else "not_observed", "x_crossings": crossings}


def measure(store: Path, label: str, live_paths: dict[str, Path], threshold_rad: float,
            evidence_paths: dict[str, Path] | None = None,
            monitor_source: Path | None = None) -> dict:
    case = CASES[label]
    evidence_paths = evidence_paths or {}
    if set(live_paths) & set(evidence_paths):
        raise ValueError("Choose one live input per object")
    if (set(live_paths) | set(evidence_paths)) - set(case["objects"]):
        raise ValueError("Live inputs contain an unknown object_id")
    root = store
    store = resolve_store(root, case["stage_id"])
    results, rows, settle, comparisons, provenance = {}, {}, {}, {}, {}
    for object_id in case["objects"]:
        evidence = None
        live = None
        layer = None
        config = TextureConfigV1(texture_family=case["family"])
        if object_id in live_paths:
            live = open_textures(live_paths[object_id])
            if live.support.object_id != object_id or live.support.layer_index is None:
                raise ValueError(f"Live result lacks the requested object or FDM layer for {object_id}")
            if live.support.discretization != "fdm" or live.support.plane != "xy":
                raise ValueError(f"Live result requires an XY FDM support for {object_id}")
            layer, config = live.support.layer_index, live.config
            config_source = str(live_paths[object_id])
            if config.texture_family != case["family"]:
                raise ValueError("Live result texture family does not match the smoke case")
        if object_id in evidence_paths:
            evidence = json.loads(evidence_paths[object_id].read_text(encoding="utf-8"))
            layer = evidence_layer(evidence, object_id)
            config, config_source = monitor_analysis_config(evidence, object_id, case["stage_id"], monitor_source)
            if config.texture_family != case["family"]:
                raise ValueError("Monitor texture family does not match the smoke case")
        stream = open_object(store, case, object_id, case["stage_id"], layer=layer)
        if evidence is not None:
            validate_evidence_support(evidence, stream.support)
        if live is not None:
            support = live.support
            if (support.orientation_sign != stream.support.orientation_sign
                    or support.grid_shape_uv != stream.support.grid_shape_uv
                    or support.periodic_axes != stream.support.periodic_axes
                    or not np.allclose(support.origin_m, stream.support.origin_m, rtol=1e-10, atol=1e-18)
                    or not np.allclose(support.cell_size_uv_m, stream.support.cell_size_uv_m, rtol=1e-10, atol=1e-18)
                    or not np.isclose(support.slice_coordinate_m, stream.support.slice_coordinate_m, rtol=1e-10, atol=1e-18)):
                raise ValueError(f"Live support geometry differs for {object_id}")
        if evidence is not None or live is not None:
            provenance[object_id] = {"layer_index": layer, "slice_coordinate_m": stream.support.slice_coordinate_m,
                                     "configuration_source": config_source, "config": config.to_dict()}
        result = track_textures(stream, config=config)
        results[object_id] = result
        rows[object_id] = _frame_rows(result)
        try:
            settle[object_id] = settle_diagnostic(
                open_object(resolve_store(root, "settle_probe"), case, object_id, "settle_probe", layer=layer),
                threshold_rad,
            )
        except (ValueError, KeyError, FileNotFoundError) as exc:
            settle[object_id] = {"status": "unavailable", "reason": str(exc), "equilibrium_verified": False}
        if live is not None:
            comparisons[object_id] = compare_live(result, live, max(stream.support.cell_size_uv_m) * 2)
        if evidence is not None:
            comparisons[object_id] = compare_evidence(result, evidence, object_id, max(stream.support.cell_size_uv_m) * 2)
    ordering = []
    times = sorted({f.time_s for r in results.values() for f in r.frame_summaries
                    if f.time_kind == "physical_s" and f.time_s is not None})
    for t in times:
        detections = []
        present = []
        for obj, result in results.items():
            matching = [f for f in result.frame_summaries if f.time_kind == "physical_s" and f.time_s is not None
                        and math.isclose(t, f.time_s, rel_tol=1e-9, abs_tol=1e-18)]
            if len(matching) == 1:
                present.append(obj)
                detections.extend(d for d in result.detections_for_frame(matching[0].frame_id) if d.center_m is not None)
        ordering.append({"time_s": t, "objects_present": present,
                         "ordering": _ordering(detections, case) if len(present) == len(results)
                         else {"status": "missing_object_frame"}})
    tracks = {obj: {"track_count": len(r.track_ids()), "gaps": list(r.gaps),
                    "tracks": _track_summary(r), "event_count": len(r.events)} for obj, r in results.items()}
    for obj, frames in rows.items():
        expected = 1 if len(results) > 1 else case["expected_cores"]
        for frame in frames:
            frame["expected_cores"] = expected
            frame["count_matches_expected"] = frame["core_count"] == expected
    seam = (_seam_evidence(results["periodic_track"], case)
            if label in {"pbc_crossing_smoke", "pbc_crossing_long"} else None)
    return {"schema": "fullmag.magnetic_array_measurement.v1", "case": label, "store": str(store),
            "stage_id": case["stage_id"], "expected_cores": case["expected_cores"],
            "frames_by_object": rows, "ordering_by_time": ordering, "tracks_by_object": tracks,
            "settling": settle, "live_comparison": comparisons or None,
            "live_analysis_provenance": provenance or None, "seam_crossing": seam,
            "convergence_verified": False,
            "notes": ["Settling angles are finite-time diagnostics, not a torque or equilibrium certificate.",
                      "A seam crossing requires a change in tracked image shift; it is not assumed.",
                      "Live comparison uses only shared physical timestamps and a two-cell association gate."]}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", required=True, choices=CASES)
    parser.add_argument("--store", required=True, type=Path, help="Run directory or its Zarr store")
    parser.add_argument("--live-result", action="append", default=[], metavar="OBJECT=PATH")
    parser.add_argument("--live-evidence", action="append", default=[], metavar="OBJECT=PATH",
                        help="JSON evidence written by verify_magnetic_texture_session.py")
    parser.add_argument("--monitor-source", type=Path,
                        help="Authored Python source declaring the matching texture monitor")
    parser.add_argument("--settle-threshold-rad", type=float, default=1e-3)
    parser.add_argument("--output", type=Path, help="New JSON report path")
    args = parser.parse_args()
    if not math.isfinite(args.settle_threshold_rad) or args.settle_threshold_rad <= 0:
        parser.error("Settling threshold must be finite and positive")
    def parse_paths(items):
        paths = {}
        for item in items:
            if "=" not in item:
                parser.error("Live inputs must be OBJECT=PATH")
            obj, path = item.split("=", 1)
            if not obj or not path or obj in paths:
                parser.error("Live object and path must be unique and nonempty")
            paths[obj] = Path(path)
        return paths
    report = measure(args.store, args.case, parse_paths(args.live_result), args.settle_threshold_rad,
                     parse_paths(args.live_evidence), args.monitor_source)
    payload = json.dumps(report, indent=2, allow_nan=False) + "\n"
    if args.output:
        with args.output.open("x", encoding="utf-8") as handle:
            handle.write(payload)
    else:
        sys.stdout.write(payload)


if __name__ == "__main__":
    main()
