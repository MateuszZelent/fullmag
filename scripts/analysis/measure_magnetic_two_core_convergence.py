#!/usr/bin/env python3
"""Compare measured two-core FDM fields at common physical times without interpolation."""
from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
from typing import Any

import numpy as np

from prepare_magnetic_two_core_convergence import CASES, OBJECT, SAMPLE_S, SCHEMA, STAGE
from fullmag.analysis.textures import TextureConfigV1, open_texture_source, track_textures
from fullmag.analysis.textures.sources import _open_zarr_root_and_closer
from fullmag.init.zarr_layouts import attrs_to_dict

TIME_ATOL_S = 1e-18
SEED_X_M = (-35e-9, 35e-9)
REGIONS = ("left-core-seed", "right-core-seed")


def resolve_store(path: Path) -> tuple[Path, str | None]:
    """Resolve exactly one completed drive stage in a managed result bundle."""
    if path.is_symlink():
        raise ValueError("Linked result roots cannot establish run identity")
    path = path.resolve()
    if not path.is_dir():
        raise FileNotFoundError(path)
    if (path / "stages").is_dir():
        return path, next((p.name for p in path.parents if p.name.startswith("run-live-")), None)
    runs = [p for p in path.glob("run-live-*") if p.is_dir()]
    if len(runs) != 1 or runs[0].is_symlink():
        raise ValueError(f"Expected one unlinked run in {path}")
    run = runs[0]
    matches = []
    for store in run.glob("*-attempt-*/main.zarr"):
        if store.is_symlink() or store.parent.is_symlink():
            raise ValueError("Linked stores cannot establish run identity")
        store.resolve().relative_to(run)
        for manifest in store.glob("stages/*/manifest.json"):
            info = json.loads(manifest.read_text())
            if info.get("stage_id") == STAGE and info.get("complete") is True:
                matches.append(store)
    if len(matches) != 1:
        raise ValueError(f"Expected one complete {STAGE} stage, got {len(matches)}")
    return matches[0], run.name


def recorded_field_metadata(store: Path, dataset: str) -> dict:
    root, close, _ = _open_zarr_root_and_closer(store)
    try:
        attrs = attrs_to_dict(root[dataset].attrs)
    finally:
        close()
    provenance = attrs.get("provenance")
    if isinstance(provenance, str):
        provenance = json.loads(provenance)
    if not isinstance(provenance, dict):
        raise ValueError("Missing selected field provenance")
    identity = attrs.get("completion_stage_identity") or {}
    if identity.get("stage_id") != STAGE:
        raise ValueError("Selected field does not certify the requested stage")
    return provenance


def validate_execution(provenance: dict, dt_s: float) -> None:
    expected = {"backend": "fdm", "device": "cpu", "precision": "double", "mode": "strict"}
    resolution = provenance.get("execution_resolution") or {}
    if (provenance.get("execution_engine") != "cpu_reference"
            or resolution.get("authored_request") != expected or resolution.get("resolved_execution") != expected
            or resolution.get("fallback_occurred") is not False):
        raise ValueError("Recorded execution is not strict FDM CPU double without fallback")
    policy = provenance.get("timestep_policy") or {}
    resolved = policy.get("resolved") or {}
    if (resolved.get("kind") != "fixed" or resolved.get("integrator") != "rk4"
            or provenance.get("resolved_integrator") != "rk4"
            or not math.isclose(float(resolved.get("timestep_s", 0)), dt_s, rel_tol=1e-10)):
        raise ValueError("Recorded timestep or integrator differs from the requested case")


def region_masks(layout: dict, nx: int, ny: int) -> dict[str, np.ndarray]:
    """Decode the native x-fastest region runs on the one-layer FDM grid."""
    if layout.get("grid_cells") != [nx, ny, 1] or layout.get("magnetic_object_id") != OBJECT:
        raise ValueError("Missing certified single-layer nanotrack layout")
    legend = layout.get("region_legend")
    runs = layout.get("region_mask_runs")
    if not isinstance(legend, list) or not isinstance(runs, list):
        raise ValueError("Missing recorded drive-region masks")
    ids = {}
    for entry in legend:
        if entry.get("object_id") == OBJECT and entry.get("region_id") in REGIONS:
            key, value = entry["region_id"], entry.get("numeric_id")
            if key in ids or type(value) is not int or value <= 0 or value in ids.values():
                raise ValueError("Ambiguous drive-region legend")
            ids[key] = value
    if set(ids) != set(REGIONS):
        raise ValueError("Both recorded drive regions are required")
    labels = np.zeros(nx * ny, dtype=np.int64)
    occupied = np.zeros(nx * ny, dtype=bool)
    for run in runs:
        if not isinstance(run, (list, tuple)) or len(run) != 3 or any(type(v) is not int for v in run):
            raise ValueError("Invalid native region run")
        start, length, label = run
        end = start + length
        if start < 0 or length <= 0 or end > labels.size or label <= 0 or np.any(occupied[start:end]):
            raise ValueError("Overlapping or out-of-range native region run")
        occupied[start:end] = True
        labels[start:end] = label
    if any(int(v) not in ids.values() for v in np.unique(labels[occupied])):
        raise ValueError("Unexpected region in the two-core model")
    masks = {key: (labels == value).reshape(ny, nx) for key, value in ids.items()}
    if not all(np.any(mask) for mask in masks.values()):
        raise ValueError("Empty recorded drive region")
    return masks


def time_index(t: float) -> int:
    if not math.isfinite(t) or t < -TIME_ATOL_S:
        raise ValueError("Invalid physical timestamp")
    index = round(t / SAMPLE_S)
    if not math.isclose(t, index * SAMPLE_S, rel_tol=0, abs_tol=TIME_ATOL_S):
        raise ValueError(f"Time {t} s is off the 2 ps sample clock")
    return index


def bind_tracks(result, expected_indices: set[int]) -> dict[int, dict]:
    """Bind the two initial cores once, then require continuous identities."""
    by_index = {}
    for frame in result.frame_summaries:
        if frame.time_kind != "physical_s" or frame.time_s is None:
            raise ValueError("A physical frame time is missing")
        idx = time_index(frame.time_s)
        if idx in by_index:
            raise ValueError("Duplicate physical frame time")
        by_index[idx] = {"q_total": frame.q_total, "cores": {}}
    if set(by_index) != expected_indices:
        raise ValueError(f"Missing or unexpected frame times: {sorted(by_index)}")
    samples = [s for s in result.tracks if s.detection_id and s.unwrapped_m is not None
               and s.time_s is not None and time_index(s.time_s) in expected_indices]
    initial = [s for s in samples if time_index(s.time_s) == min(expected_indices)]
    if len(initial) != 2 or len({s.track_id for s in initial}) != 2:
        raise ValueError("Two distinct initial tracks are required")
    initial.sort(key=lambda s: s.unwrapped_m[0])
    mapping = {}
    for side, sample, x in zip(("left", "right"), initial, SEED_X_M):
        if math.dist(sample.unwrapped_m, (x, 0.0)) > 19e-9:
            raise ValueError("Initial core is outside its authored seed")
        mapping[sample.track_id] = (side, sample.segment_id)
    for sample in samples:
        idx = time_index(sample.time_s)
        if sample.track_id not in mapping:
            raise ValueError("Unexpected track identity")
        side, segment = mapping[sample.track_id]
        if sample.segment_id != segment or side in by_index[idx]["cores"]:
            raise ValueError("Track segment changed or repeated")
        if sample.q_local is None or not all(math.isfinite(v) for v in (*sample.unwrapped_m, sample.q_local)):
            raise ValueError("Missing or non-finite local charge or position")
        by_index[idx]["cores"][side] = {"position_m": list(sample.unwrapped_m), "q": sample.q_local,
                                        "quality": sample.quality}
    if any(set(row["cores"]) != {"left", "right"} or row["q_total"] is None
           or not math.isfinite(row["q_total"]) for row in by_index.values()):
        raise ValueError("Incomplete core or charge coverage")
    return by_index


def read_case(path: Path, h: float, dt: float, duration_s: float, *, baseline: bool = False) -> dict:
    store, run_id = resolve_store(path)
    stream = open_texture_source(store, stage_id=STAGE, object_id=OBJECT, plane="xy")
    support = stream.support
    if (support.discretization != "fdm" or support.plane != "xy" or support.object_id != OBJECT
            or support.grid_shape_uv is None or support.cell_size_uv_m is None):
        raise ValueError("Expected an XY FDM nanotrack")
    nx, ny = support.grid_shape_uv
    du, dv = support.cell_size_uv_m
    if not np.allclose([du, dv], [h, h], rtol=1e-10, atol=1e-18):
        raise ValueError("Recorded grid spacing differs from the case")
    if not np.allclose([nx * du, ny * dv], [160e-9, 80e-9], rtol=1e-10, atol=1e-18):
        raise ValueError("Recorded physical extent differs from the source model")
    if not np.allclose(support.origin_m[:2], [-80e-9, -40e-9], rtol=1e-10, atol=1e-18):
        raise ValueError("Recorded origin differs from the centered source model")
    if any(support.periodic_axes) or support.active_mask is None or not np.all(support.active_mask):
        raise ValueError("Expected a complete nonperiodic rectangular active mask")
    provenance = recorded_field_metadata(store, stream.source.dataset_id)
    validate_execution(provenance, dt)
    layout = provenance.get("layout") or {}
    masks = region_masks(layout, nx, ny)
    frames = []
    for frame in stream:
        if frame.time_kind != "physical_s" or frame.source_time_s is None:
            raise ValueError("Physical frame time is missing")
        if frame.source_time_s <= duration_s + TIME_ATOL_S:
            frames.append(frame)
    indices = [time_index(frame.source_time_s) for frame in frames]
    if len(indices) != len(set(indices)) or indices != sorted(indices) or len(indices) < 2:
        raise ValueError("Insufficient or unordered physical sample times")
    expected = set(indices) if baseline else set(range(round(duration_s / SAMPLE_S) + 1))
    if not baseline and set(indices) != expected:
        raise ValueError(f"Expected 2 ps sampling through {duration_s:g} s, got {indices}")
    result = track_textures(frames, source=stream.source, support=support,
                            config=TextureConfigV1(texture_family="skyrmion", max_cores=2))
    rows = bind_tracks(result, expected)
    build = provenance.get("build_identity") or {}
    return {"rows": rows, "masks": masks, "h_m": h, "run_id": run_id,
            "source_id": stream.source.source_id, "content_hash": stream.source.content_hash,
            "build_identity": build, "execution_resolution": provenance["execution_resolution"],
            "timestep_s": dt, "grid_shape": [nx, ny]}


def mask_overlap(a: dict, b: dict) -> dict:
    """Compare rasterized regions on the finest common physical pixel grid."""
    fine = min(a["h_m"], b["h_m"])
    out = {}
    for region in REGIONS:
        masks = []
        for lane in (a, b):
            ratio = round(lane["h_m"] / fine)
            if not math.isclose(ratio * fine, lane["h_m"], rel_tol=1e-10):
                raise ValueError("Grid sizes are not integer nested")
            masks.append(np.repeat(np.repeat(lane["masks"][region], ratio, axis=0), ratio, axis=1))
        x, y = masks
        if x.shape != y.shape:
            raise ValueError("Region mask extents differ")
        union = int(np.sum(x | y))
        out[region] = {"intersection_over_union": float(np.sum(x & y) / union) if union else None,
                       "symmetric_difference_m2": float(np.sum(x ^ y) * fine**2)}
    return out


def compare(a: dict, b: dict, *, allow_sparse: bool = False) -> dict:
    ia, ib = set(a["rows"]), set(b["rows"])
    if not allow_sparse and ia != ib:
        raise ValueError("Run sample clocks differ")
    if math.isclose(a["h_m"], b["h_m"], rel_tol=1e-12):
        if any(not np.array_equal(a["masks"][r], b["masks"][r]) for r in REGIONS):
            raise ValueError("Same-grid runs have different recorded drive masks")
    common = sorted(ia & ib)
    if len(common) < 2:
        raise ValueError("At least two common physical times are required")
    distances, charge_errors, total_errors = [], [], []
    for idx in common:
        ra, rb = a["rows"][idx], b["rows"][idx]
        total_errors.append(abs(ra["q_total"] - rb["q_total"]))
        for side in ("left", "right"):
            ca, cb = ra["cores"][side], rb["cores"][side]
            distances.append(math.dist(ca["position_m"], cb["position_m"]))
            charge_errors.append(abs(ca["q"] - cb["q"]))
    return {"sample_times_s": [i * SAMPLE_S for i in common],
            "position_rms_m": float(np.sqrt(np.mean(np.square(distances)))),
            "position_max_m": max(distances), "local_q_max_abs": max(charge_errors),
            "total_q_max_abs": max(total_errors), "region_mask_overlap": mask_overlap(a, b)}


def verify_activation(path: Path, run_id: str | None, script_sha256: str) -> None:
    """Bind the terminal activation receipt to this exact generated source and run."""
    receipt = json.loads(path.read_text())
    if (not run_id or receipt.get("schema") != "fullmag.docker-dev-run-script.v1"
            or receipt.get("run_id") != run_id or receipt.get("source_sha256") != script_sha256
            or receipt.get("status") != "completed" or receipt.get("outcome") != "completed"
            or receipt.get("state") != "terminal" or receipt.get("exit_code") != 0
            or not receipt.get("request_id") or not receipt.get("session_id") or not receipt.get("attempt")):
        raise ValueError("Terminal activation receipt does not match the script and run")


def analyze(series_dir: Path, results_dir: Path, baseline: Path | None = None,
            activations: Path | None = None) -> dict:
    manifest = json.loads((series_dir / "series.json").read_text())
    if manifest.get("schema") != SCHEMA or set(manifest.get("cases", {})) != set(CASES):
        raise ValueError("Invalid convergence series manifest")
    duration = manifest["duration_s"]
    from prepare_magnetic_two_core_convergence import validate_cases
    validate_cases(duration)
    if not math.isclose(manifest["sample_period_s"], SAMPLE_S, rel_tol=1e-12):
        raise ValueError("Unexpected sample period")
    lanes, errors = {}, {}
    for case, (h, dt) in CASES.items():
        try:
            spec = manifest["cases"][case]
            if spec["script"] != f"{case}.py" or spec["cell_m"] != [h, h, 2e-9] or spec["dt_s"] != dt:
                raise ValueError("Manifest case parameters differ from the defined series")
            digest = hashlib.sha256((series_dir / f"{case}.py").read_bytes()).hexdigest()
            if digest != spec["sha256"]:
                raise ValueError("Generated source hash changed")
            lane = read_case(results_dir / f"{case}.zarr", h, dt, duration)
            if activations is not None:
                verify_activation(activations / f"{case}.json", lane["run_id"], digest)
            lanes[case] = lane
        except (ValueError, KeyError, OSError, TypeError) as exc:
            errors[case] = f"{type(exc).__name__}: {exc}"
    pairs = (("h4_dt025", "h2_dt025"), ("h2_dt025", "h1_dt025"), ("h2_dt050", "h2_dt025"))
    comparisons = {}
    for a, b in pairs:
        if a in lanes and b in lanes:
            key = f"{a}__{b}"
            try:
                comparisons[key] = compare(lanes[a], lanes[b])
            except (ValueError, KeyError) as exc:
                errors[key] = str(exc)
    spatial_order = {}
    coarse = comparisons.get("h4_dt025__h2_dt025")
    fine = comparisons.get("h2_dt025__h1_dt025")
    if coarse and fine:
        for metric in ("position_rms_m", "position_max_m", "local_q_max_abs", "total_q_max_abs"):
            a, b = coarse[metric], fine[metric]
            spatial_order[metric] = {
                "coarse_difference": a, "fine_difference": b,
                "apparent_order": math.log2(a / b) if a > 0 and b > 0 else None,
                "difference_decreased": b < a,
            }
    if baseline is not None:
        try:
            reference = read_case(baseline, 2e-9, 0.1e-12, duration, baseline=True)
            if "h2_dt025" in lanes:
                comparisons["existing_baseline__h2_dt025"] = compare(reference, lanes["h2_dt025"], allow_sparse=True)
        except (ValueError, KeyError, OSError, TypeError) as exc:
            errors["existing_baseline"] = f"{type(exc).__name__}: {exc}"
    public_lanes = {
        k: {**{key: val for key, val in lane.items() if key not in ("rows", "masks")},
            "samples": [{"time_s": idx * SAMPLE_S, **row} for idx, row in sorted(lane["rows"].items())],
            "terminal_activation_verified": activations is not None}
        for k, lane in lanes.items()
    }
    build_ids = {lane["build_identity"].get("source_snapshot_sha256") for lane in lanes.values()}
    same_build = len(build_ids) == 1 and None not in build_ids
    return {"schema": "fullmag.magnetic_two_core_solver_measurement.v1", "lanes": public_lanes,
            "comparisons": comparisons, "spatial_order_diagnostic": spatial_order, "errors": errors,
            "all_cases_measured": len(lanes) == len(CASES) and not errors,
            "same_recorded_build_snapshot": same_build, "solver_convergence_verified": False,
            "limitations": [
                "Only common physical times are compared, without interpolation.",
                "Region masks are rerasterized; overlap is reported and differences include mask geometry effects.",
                "Two timestep levels do not establish an observed temporal order.",
                "Script hashes identify the generated files; without a terminal activation receipt they do not prove which script produced a run.",
                "The exchange-only bound excludes other fields; short transients do not establish equilibrium or drift.",
                "Convergence requires acceptance tolerances and further refinement if differences are not small.",
            ]}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--series-dir", required=True, type=Path)
    parser.add_argument("--results-dir", type=Path, help="Defaults to the generated script directory")
    parser.add_argument("--baseline", type=Path, help="Optional earlier 2 nm, 0.1 ps run bundle")
    parser.add_argument("--activation-dir", type=Path, help="Optional terminal receipts named <case>.json")
    parser.add_argument("--output", type=Path, help="New JSON report path")
    args = parser.parse_args()
    report = analyze(args.series_dir, args.results_dir or args.series_dir, args.baseline, args.activation_dir)
    payload = json.dumps(report, indent=2, allow_nan=False) + "\n"
    if args.output:
        with args.output.open("x", encoding="utf-8") as out:
            out.write(payload)
    else:
        print(payload, end="")
    return 0 if report["all_cases_measured"] and report["same_recorded_build_snapshot"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
