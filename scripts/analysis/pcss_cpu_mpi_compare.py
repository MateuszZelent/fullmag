#!/usr/bin/env python3
"""Compare reserved CPU MPI runs within each solver lane.

Layout: ROOT/{fdm,fem}/{1,2,3}/{1,2,3}/, with one field shard per rank.
The second and third directory levels are node/rank count and repetition.
The solver writes little-endian uint64 IDs followed by three float64 values.
Each lane uses its own 1-node, repetition-1 reference. FEM IDs identify
magnetic grid vertices, while FDM IDs identify cells.
"""
from __future__ import annotations

import argparse
import csv
from dataclasses import dataclass
import hashlib
import json
import math
from pathlib import Path
import re
import sys
from typing import Any

import numpy as np


TRAJECTORY_COLUMNS = (
    "time_s", "exchange_j", "zeeman_j", "demag_j", "max_torque", "max_unit_error", "mx", "my", "mz",
)
RESOURCE_COLUMNS = ("rank", "solve_seconds", "peak_rss_kib")
FIELD_DTYPE = np.dtype([("id", "<u8"), ("m", "<f8", (3,))])
INTEGER = re.compile(r"[0-9]+\Z")
NUMBER = re.compile(r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?\Z")


@dataclass
class Run:
    path: Path
    model: dict[str, Any]
    input_text: str
    trajectory: np.ndarray
    resources: list[dict[str, int | float]]
    ids: np.ndarray
    magnetization: np.ndarray
    measure: dict[str, Any] | None
    files: dict[str, str]


def digest(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def integer(token: str) -> int:
    if not INTEGER.fullmatch(token):
        raise ValueError(f"invalid integer {token!r}")
    return int(token)


def number(token: str) -> float:
    if not NUMBER.fullmatch(token):
        raise ValueError(f"invalid number {token!r}")
    value = float(token)
    if not math.isfinite(value):
        raise ValueError(f"non-finite number {token!r}")
    return value


def read_model(path: Path, lane: str) -> tuple[dict[str, Any], str]:
    raw = path.read_bytes()
    if not 0 < len(raw) < 4096:
        raise ValueError("input.txt must contain fewer than 4096 bytes")
    text = raw.decode("ascii")
    t = text.split()
    if len(t) != 21 or t[0] != "fullmag.cpu_mpi.box.v1" or t[1] != lane:
        raise ValueError("invalid input schema or engine")
    cells = [integer(v) for v in t[2:5]]
    spacing = [number(v) for v in t[5:8]]
    steps = integer(t[8])
    dt, ms, exchange, alpha, gamma0 = map(number, t[9:14])
    m0 = [number(v) for v in t[14:17]]
    field = [number(v) for v in t[17:20]]
    if t[20] not in ("0", "1"):
        raise ValueError("invalid demag flag")
    if (any(not 1 <= c <= 512 for c in cells)
            or math.prod(cells) > (1048576 if lane == "fdm" else 131072)
            or any(not 1e-12 <= h <= 1e-3 for h in spacing)
            or not 1 <= steps <= 100000 or not 1e-21 <= dt <= 1e-9
            or not 0 < ms <= 1e8 or not 0 <= exchange <= 1e-6
            or not 0 <= alpha <= 10 or not 0 < gamma0 <= 1e9
            or abs(math.hypot(*m0) - 1) > 1e-10 or any(abs(v) > 1e9 for v in field)):
        raise ValueError("input values outside solver domain")
    return dict(schema=t[0], engine=lane, cells=cells, spacing_m=spacing, steps=steps,
                dt_s=dt, ms_a_m=ms, aex_j_m=exchange, alpha=alpha, gamma0_m_a_s=gamma0,
                m0=m0, field_a_m=field, demag=t[20] == "1"), text


def csv_rows(path: Path, columns: tuple[str, ...]) -> list[list[str]]:
    with path.open(newline="", encoding="ascii") as f:
        reader = csv.reader(f, strict=True)
        if tuple(next(reader, ())) != columns:
            raise ValueError(f"invalid {path.name} header")
        rows = list(reader)
    if any(len(row) != len(columns) for row in rows):
        raise ValueError(f"invalid {path.name} row length")
    return rows


def unique_object(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    obj: dict[str, Any] = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError(f"duplicate JSON key {key!r}")
        obj[key] = value
    return obj


def invalid_constant(value: str) -> None:
    raise ValueError(f"invalid JSON constant {value}")


def load_run(path: Path, lane: str, nodes: int) -> Run:
    """Load and validate one complete run. Arrays are ordered by canonical ID."""
    if lane not in ("fdm", "fem") or nodes not in (1, 2, 3):
        raise ValueError("invalid lane or node count")
    path = Path(path)
    try:
        model, input_text = read_model(path / "input.txt", lane)
        rows = csv_rows(path / "trajectory.csv", TRAJECTORY_COLUMNS)
        if len(rows) != model["steps"]:
            raise ValueError("trajectory step count mismatch")
        trajectory = np.array([[number(v) for v in row] for row in rows], dtype=np.float64)
        times = trajectory[:, 0]
        expected_times = model["dt_s"] * np.arange(1, model["steps"] + 1, dtype=np.float64)
        if (np.any(np.diff(times) <= 0) or not np.allclose(times, expected_times, rtol=2e-10, atol=0)
                or np.any(trajectory[:, 4:6] < 0)):
            raise ValueError("invalid trajectory time or error metrics")
        if not model["demag"] and np.any(trajectory[:, 3] != 0):
            raise ValueError("nonzero demag energy with demag disabled")

        rows = csv_rows(path / "resources.csv", RESOURCE_COLUMNS)
        resources = [dict(rank=integer(r), solve_seconds=number(t), peak_rss_kib=integer(k))
                     for r, t, k in rows]
        resources.sort(key=lambda r: r["rank"])
        if (len(resources) != nodes or [r["rank"] for r in resources] != list(range(nodes))
                or any(r["solve_seconds"] <= 0 or r["peak_rss_kib"] <= 0 for r in resources)):
            raise ValueError("invalid rank resources")

        expected_shards = {f"field-{r}.bin" for r in range(nodes)}
        if {p.name for p in path.glob("field-*.bin")} != expected_shards:
            raise ValueError("missing or unexpected field shard")
        shards = []
        for rank in range(nodes):
            shard = path / f"field-{rank}.bin"
            if shard.stat().st_size % FIELD_DTYPE.itemsize:
                raise ValueError(f"truncated {shard.name}")
            shards.append(np.fromfile(shard, dtype=FIELD_DTYPE))
        points = np.concatenate(shards)
        count = math.prod(c + (lane == "fem") for c in model["cells"])
        if len(points) != count:
            raise ValueError("field point count mismatch")
        points = points[np.argsort(points["id"], kind="stable")]
        ids = points["id"].copy()
        magnetization = points["m"].copy()
        if not np.array_equal(ids, np.arange(count, dtype=np.uint64)):
            raise ValueError("duplicate, missing or out-of-range field ID")
        if not np.all(np.isfinite(magnetization)):
            raise ValueError("non-finite field")
        final_norm_error = float(np.max(np.abs(np.hypot.reduce(magnetization, axis=1) - 1)))
        if not math.isfinite(final_norm_error) or final_norm_error > trajectory[-1, 5] + 1e-10:
            raise ValueError("final field norm disagrees with reported maximum")

        measure = None
        if (path / "measure.json").exists():
            measure = json.loads((path / "measure.json").read_text(encoding="utf-8"),
                                 object_pairs_hook=unique_object, parse_constant=invalid_constant)
            if (not isinstance(measure, dict) or type(measure.get("wall_seconds")) not in (int, float)
                    or not math.isfinite(measure["wall_seconds"]) or measure["wall_seconds"] <= 0
                    or not isinstance(measure.get("job_id"), str) or not measure["job_id"].strip()
                    or not isinstance(measure.get("hosts"), list) or len(measure["hosts"]) != nodes
                    or any(not isinstance(h, str) or not h.strip() for h in measure["hosts"])
                    or len(set(measure["hosts"])) != nodes):
                raise ValueError("invalid measure.json")
            # Reject non-finite numeric values in optional extra metadata as well.
            json.dumps(measure, allow_nan=False)
        files = ["input.txt", "trajectory.csv", "resources.csv", *sorted(expected_shards)]
        if measure is not None:
            files.append("measure.json")
        return Run(path, model, input_text, trajectory, resources, ids, magnetization, measure,
                   {name: digest(path / name) for name in files})
    except (OSError, UnicodeError, csv.Error, ValueError, OverflowError) as exc:
        raise ValueError(f"{path}: {exc}") from exc


def physical_model(model: dict[str, Any]) -> dict[str, Any]:
    """Describe the box and model independently of the lane's discretization."""
    return dict(
        schema=model["schema"],
        dimensions_m=[n * h for n, h in zip(model["cells"], model["spacing_m"])],
        **{key: model[key] for key in ("steps", "dt_s", "ms_a_m", "aex_j_m", "alpha",
                                       "gamma0_m_a_s", "m0", "field_a_m", "demag")},
    )


def same_physical_model(left: dict[str, Any], right: dict[str, Any]) -> bool:
    a, b = physical_model(left), physical_model(right)
    dims_a, dims_b = a.pop("dimensions_m"), b.pop("dimensions_m")
    # Products of cell count and spacing can differ by floating-point rounding.
    return (a == b and len(dims_a) == len(dims_b) and
            all(math.isclose(x, y, rel_tol=8 * sys.float_info.epsilon, abs_tol=0.0)
                for x, y in zip(dims_a, dims_b)))


def difference_metrics(values: np.ndarray, reference: np.ndarray) -> tuple[float, float | None, float]:
    difference = float(np.max(np.abs(values - reference)))
    scale = float(np.max(np.abs(reference)))
    return difference, difference / scale if scale else (0.0 if not difference else None), scale


def compare_run(run: Run, reference: Run) -> dict[str, Any]:
    """Compare fields and observables against the same lane's canonical reference."""
    if run.model != reference.model or not np.array_equal(run.ids, reference.ids):
        raise ValueError(f"{run.path}: model or ID mismatch")
    if not np.array_equal(run.trajectory[:, 0], reference.trajectory[:, 0]):
        raise ValueError(f"{run.path}: trajectory times differ from reference")
    try:
        with np.errstate(over="raise", invalid="raise"):
            delta = run.magnetization - reference.magnetization
            mean_delta = run.trajectory[:, 6:9] - reference.trajectory[:, 6:9]
            energy = np.sum(run.trajectory[:, 1:4], axis=1)
            ref_energy = np.sum(reference.trajectory[:, 1:4], axis=1)
            energy_delta = float(np.max(np.abs(energy - ref_energy)))
            ref_scale = float(np.max(np.abs(ref_energy)))
            metrics = dict(
                field_max_abs=float(np.max(np.abs(delta))),
                field_rms=float(np.sqrt(np.mean(delta * delta))),
                field_rms_vector=float(np.sqrt(np.mean(np.sum(delta * delta, axis=1)))),
                trajectory_mean_max_abs=float(np.max(np.abs(mean_delta))),
                trajectory_total_energy_max_abs_j=energy_delta,
                trajectory_total_energy_relative=energy_delta / ref_scale if ref_scale else (0.0 if not energy_delta else None),
                reference_max_abs_total_energy_j=ref_scale,
                final_field_max_unit_error=float(np.max(np.abs(np.hypot.reduce(run.magnetization, axis=1) - 1))),
                trajectory_max_unit_error=float(np.max(run.trajectory[:, 5])),
            )
            for name, column in (("exchange", 1), ("zeeman", 2), ("demag", 3)):
                absolute, relative, scale = difference_metrics(
                    run.trajectory[:, column], reference.trajectory[:, column])
                metrics[f"trajectory_{name}_energy_max_abs_j"] = absolute
                metrics[f"trajectory_{name}_energy_relative"] = relative
                metrics[f"reference_max_abs_{name}_energy_j"] = scale
            absolute, relative, scale = difference_metrics(run.trajectory[:, 4], reference.trajectory[:, 4])
            metrics["trajectory_torque_max_abs_a_m"] = absolute
            metrics["trajectory_torque_relative"] = relative
            metrics["reference_max_abs_torque_a_m"] = scale
    except FloatingPointError as exc:
        raise ValueError(f"{run.path}: non-finite comparison") from exc
    if any(v is not None and not math.isfinite(v) for v in metrics.values()):
        raise ValueError(f"{run.path}: non-finite comparison")
    return metrics


def summarize_run(run: Run, reference: Run, root: Path) -> dict[str, Any]:
    seconds = [float(r["solve_seconds"]) for r in run.resources]
    rss = [int(r["peak_rss_kib"]) for r in run.resources]
    last = run.trajectory[-1]
    return dict(path=str(run.path.relative_to(root)), input_text=run.input_text,
                file_sha256=run.files, measure=run.measure, resources=run.resources,
                trajectory=run.trajectory.tolist(), loop_seconds_max_rank=max(seconds),
                peak_rss_kib_max_rank=max(rss), peak_rss_kib_sum_ranks=sum(rss),
                final_mean=last[6:9].tolist(), final_energy_components_j=last[1:4].tolist(),
                final_total_energy_j=float(np.sum(last[1:4])), comparison=compare_run(run, reference))


def analyze(root: Path) -> dict[str, Any]:
    """Return a JSON-serializable report. Never compare fields across solver lanes."""
    root = Path(root)
    result: dict[str, Any] = dict(schema="fullmag.pcss_cpu_mpi.compare.v1",
        trajectory_columns=list(TRAJECTORY_COLUMNS), resource_columns=list(RESOURCE_COLUMNS),
        reference="same lane, nodes=1, repetition=1",
        energy_relative_definition="max_t |E-E_ref| / max_t |E_ref|; null if reference is zero and error is nonzero",
        rss_definition="Linux peak RSS in KiB; sum of rank peaks is not a simultaneous peak",
        field_rms_definition="RMS over all scalar components; field_rms_vector is RMS of vector lengths over points",
        lane_layout="one MPI rank per node",
        lanes={})
    common_model = None
    for lane in ("fdm", "fem"):
        reference = load_run(root / lane / "1" / "1", lane, 1)
        if common_model is None:
            common_model = reference.model
            result["physical_model"] = physical_model(reference.model)
        elif not same_physical_model(reference.model, common_model):
            raise ValueError(f"{reference.path}: physical model differs across solver lanes")
        groups: dict[str, Any] = {}
        baseline_loop = baseline_wall = None
        for nodes in (1, 2, 3):
            runs = []
            for repetition in (1, 2, 3):
                run = reference if nodes == repetition == 1 else load_run(root / lane / str(nodes) / str(repetition), lane, nodes)
                if run.model != reference.model:
                    raise ValueError(f"{run.path}: model differs from lane reference")
                runs.append(summarize_run(run, reference, root))
            loop = float(np.median([r["loop_seconds_max_rank"] for r in runs]))
            walls = [r["measure"]["wall_seconds"] for r in runs if r["measure"] is not None]
            wall = float(np.median(walls)) if len(walls) == 3 else None
            if nodes == 1:
                baseline_loop, baseline_wall = loop, wall
            groups[str(nodes)] = dict(runs=runs, median_loop_seconds=loop, median_wall_seconds=wall,
                wall_measurements=len(walls), loop_speedup=baseline_loop / loop,
                wall_speedup=baseline_wall / wall if baseline_wall is not None and wall is not None else None,
                peak_rss_kib_max_rank=max(r["peak_rss_kib_max_rank"] for r in runs),
                peak_rss_kib_sum_ranks_max=max(r["peak_rss_kib_sum_ranks"] for r in runs))
        result["lanes"][lane] = dict(model=reference.model, nodes=groups)
    return result


def print_summary(report: dict[str, Any]) -> None:
    for lane, data in report["lanes"].items():
        print(f"{lane.upper()} (reference 1/1)")
        for nodes, group in data["nodes"].items():
            wall = group["median_wall_seconds"]
            wall_text = f"{wall:.6g}s" if wall is not None else "n/a"
            print(f"  {nodes} nodes  loop {group['median_loop_seconds']:.6g}s  wall {wall_text}  "
                  f"speedup {group['loop_speedup']:.4g}x  RSS max {group['peak_rss_kib_max_rank']} KiB  "
                  f"sum-peaks max {group['peak_rss_kib_sum_ranks_max']} KiB")
            for rep, run in enumerate(group["runs"], 1):
                c = run["comparison"]
                w = run["measure"]["wall_seconds"] if run["measure"] is not None else None
                w_text = f"{w:.6g}s" if w is not None else "n/a"
                print(f"    rep {rep}  loop {run['loop_seconds_max_rank']:.6g}s  wall {w_text}  "
                      f"field max {c['field_max_abs']:.3g} rms-component {c['field_rms']:.3g}  "
                      f"rms-vector {c['field_rms_vector']:.3g}  mean max {c['trajectory_mean_max_abs']:.3g}  "
                      f"torque max {c['trajectory_torque_max_abs_a_m']:.3g} A/m  "
                      f"energy components max {c['trajectory_exchange_energy_max_abs_j']:.3g}/"
                      f"{c['trajectory_zeeman_energy_max_abs_j']:.3g}/"
                      f"{c['trajectory_demag_energy_max_abs_j']:.3g} J  "
                      f"energy max {c['trajectory_total_energy_max_abs_j']:.3g} J  "
                      f"relative {c['trajectory_total_energy_relative']}  "
                      f"norm max {c['trajectory_max_unit_error']:.3g}  "
                      f"final mean {run['final_mean']}  E {run['final_total_energy_j']:.6g} J")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        report = analyze(args.root)
        with args.output.open("w", encoding="utf-8") as f:
            json.dump(report, f, indent=2, allow_nan=False)
            f.write("\n")
        print_summary(report)
    except (OSError, ValueError, OverflowError) as exc:
        print(f"comparison failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
