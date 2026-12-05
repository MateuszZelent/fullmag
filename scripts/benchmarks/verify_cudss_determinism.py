"""Two-run bitwise determinism verification harness for cuDSS 0.8 (Issue #584 Finding 5).

Runs ``scripts/benchmarks/fem_memory_transfer_case.py`` twice with identical
inputs across 110+ steps using ``FEM_CASE_GPU_STRATEGY=cudss`` and
``FULLMAG_FEM_DEMAG_CUDSS_DETERMINISTIC=1``, then compares final state summaries,
scalar tables, and emitted numeric fields bit-for-bit (and reports max abs diff
if any mismatch occurs).

Example inside the Docker GPU DEV container::

    python3 scripts/benchmarks/verify_cudss_determinism.py \
        --steps 110 --hmax 4e-9 --out-dir /build/perf/cudss-det-check
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import math
import os
import subprocess
import sys
import tempfile
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any


@dataclass(frozen=True)
class DeterminismComparison:
    passed: bool
    bitwise_identical: bool
    compared_files: list[str]
    max_abs_diff: float
    mismatches: list[str]
    file_hashes_a: dict[str, str]
    file_hashes_b: dict[str, str]


_TRANSIENT_JSON_KEYS = frozenset(
    {
        "wall_time_s",
        "wall_time_ms",
        "wall_time_ns",
        "elapsed_s",
        "elapsed_ms",
        "elapsed_ns",
        "timestamp",
        "timestamp_utc",
        "started_at",
        "started_at_utc",
        "finished_at",
        "finished_at_utc",
        "output_dir",
        "run_dir",
        "run_id",
        "artifact_dir",
        "workspace_dir",
        "session_id",
        "reservation_id",
        "selection_reason",
        "pid",
        "hostname",
        "host_wall_time_ns",
        "setup_wall_time_ns",
        "solver_apply_wall_time_ns",
        "analysis_ms",
        "factorization_ms",
    }
)

_TRANSIENT_CSV_COLUMNS = frozenset(
    {
        "wall_time_s",
        "wall_time_ms",
        "wall_time_ns",
        "elapsed_s",
        "elapsed_ms",
        "elapsed_ns",
        "timestamp",
        "timestamp_utc",
        "host_rss_mb",
        "gpu_mem_mb",
    }
)


def _is_non_physics_telemetry(rel_posix: str) -> bool:
    parts = Path(rel_posix).parts
    return bool(parts) and parts[0] == "performance"


def _strip_transient(obj: Any) -> Any:
    if isinstance(obj, dict):
        return {
            k: _strip_transient(v)
            for k, v in obj.items()
            if k not in _TRANSIENT_JSON_KEYS and not k.endswith("_wall_time_ns") and not k.endswith("_wall_time_ms")
        }
    if isinstance(obj, list):
        return [_strip_transient(item) for item in obj]
    return obj


def _numeric_max_diff(a: Any, b: Any, path: str, mismatches: list[str]) -> float:
    if isinstance(a, bool) or isinstance(b, bool):
        if a != b:
            mismatches.append(f"{path}: {a!r} != {b!r}")
            return math.inf
        return 0.0
    if isinstance(a, (int, float)) and isinstance(b, (int, float)):
        fa, fb = float(a), float(b)
        if math.isnan(fa) and math.isnan(fb):
            return 0.0
        diff = abs(fa - fb)
        if fa != fb:
            mismatches.append(f"{path}: {fa!r} != {fb!r} (diff={diff:.3e})")
        return diff
    if isinstance(a, dict) and isinstance(b, dict):
        keys = sorted(set(a) | set(b))
        max_d = 0.0
        for key in keys:
            if key not in a or key not in b:
                mismatches.append(f"{path}.{key}: missing in one run")
                return math.inf
            max_d = max(max_d, _numeric_max_diff(a[key], b[key], f"{path}.{key}", mismatches))
        return max_d
    if isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            mismatches.append(f"{path}: list length {len(a)} != {len(b)}")
            return math.inf
        max_d = 0.0
        for idx, (va, vb) in enumerate(zip(a, b)):
            max_d = max(max_d, _numeric_max_diff(va, vb, f"{path}[{idx}]", mismatches))
        return max_d
    if a != b:
        mismatches.append(f"{path}: {a!r} != {b!r}")
        return math.inf
    return 0.0


def _compare_table_files(path_a: Path, path_b: Path, label: str, mismatches: list[str]) -> tuple[bool, float]:
    text_a = path_a.read_text(encoding="utf-8")
    text_b = path_b.read_text(encoding="utf-8")
    if text_a == text_b:
        return True, 0.0

    rows_a = [row for row in csv.reader(text_a.splitlines()) if row]
    rows_b = [row for row in csv.reader(text_b.splitlines()) if row]
    if len(rows_a) != len(rows_b):
        mismatches.append(f"{label}: row count {len(rows_a)} != {len(rows_b)}")
        return False, math.inf

    header = rows_a[0] if rows_a and rows_b and rows_a[0] == rows_b[0] else []
    ignored_cols = {
        idx
        for idx, col in enumerate(header)
        if col.strip() in _TRANSIENT_CSV_COLUMNS
        or col.strip().endswith("_wall_time_ns")
        or col.strip().endswith("_wall_time_ms")
    }

    max_diff = 0.0
    any_mismatch = False
    for r_idx, (ra, rb) in enumerate(zip(rows_a, rows_b)):
        if len(ra) != len(rb):
            mismatches.append(f"{label}[row {r_idx}]: col count {len(ra)} != {len(rb)}")
            return False, math.inf
        for c_idx, (ca, cb) in enumerate(zip(ra, rb)):
            if r_idx > 0 and c_idx in ignored_cols:
                continue
            if ca == cb:
                continue
            any_mismatch = True
            try:
                fa, fb = float(ca), float(cb)
            except ValueError:
                mismatches.append(f"{label}[{r_idx},{c_idx}]: {ca!r} != {cb!r}")
                return False, math.inf
            diff = abs(fa - fb)
            max_diff = max(max_diff, diff)
            mismatches.append(f"{label}[{r_idx},{c_idx}]: {ca} != {cb} (diff={diff:.3e})")
    return (not any_mismatch), max_diff


def _sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()[:16]


def compare_run_outputs(
    dir_a: Path,
    dir_b: Path,
    *,
    stdout_json_a: dict[str, Any] | None = None,
    stdout_json_b: dict[str, Any] | None = None,
) -> DeterminismComparison:
    """Compare physics outputs of two independent runs for bitwise determinism."""
    compared: list[str] = []
    mismatches: list[str] = []
    hashes_a: dict[str, str] = {}
    hashes_b: dict[str, str] = {}
    max_diff = 0.0
    bitwise = True

    if stdout_json_a is not None and stdout_json_b is not None:
        compared.append("<stdout_json>")
        clean_a = _strip_transient(stdout_json_a)
        clean_b = _strip_transient(stdout_json_b)
        diff = _numeric_max_diff(clean_a, clean_b, "stdout_json", mismatches)
        if diff > 0.0 or mismatches:
            bitwise = False
            max_diff = max(max_diff, diff)

    candidate_patterns = ("*.csv", "*.tsv", "table*.txt", "m_final*.json", "*.npy")
    files_a: dict[str, Path] = {}
    files_b: dict[str, Path] = {}
    for pattern in candidate_patterns:
        for p in sorted(dir_a.rglob(pattern)):
            rel = p.relative_to(dir_a).as_posix()
            if not _is_non_physics_telemetry(rel):
                files_a[rel] = p
        for p in sorted(dir_b.rglob(pattern)):
            rel = p.relative_to(dir_b).as_posix()
            if not _is_non_physics_telemetry(rel):
                files_b[rel] = p

    all_rel = sorted(set(files_a) | set(files_b))
    for rel in all_rel:
        if rel not in files_a or rel not in files_b:
            bitwise = False
            max_diff = math.inf
            mismatches.append(f"{rel}: present in only one run directory")
            continue
        pa, pb = files_a[rel], files_b[rel]
        compared.append(rel)
        hashes_a[rel] = _sha256(pa)
        hashes_b[rel] = _sha256(pb)
        if hashes_a[rel] == hashes_b[rel]:
            continue
        if pa.suffix == ".json":
            ja = _strip_transient(json.loads(pa.read_text(encoding="utf-8")))
            jb = _strip_transient(json.loads(pb.read_text(encoding="utf-8")))
            before = len(mismatches)
            diff = _numeric_max_diff(ja, jb, rel, mismatches)
            if diff > 0.0 or len(mismatches) > before:
                bitwise = False
                max_diff = max(max_diff, diff)
        elif pa.suffix in {".csv", ".tsv", ".txt"}:
            eq, diff = _compare_table_files(pa, pb, rel, mismatches)
            if not eq:
                bitwise = False
                max_diff = max(max_diff, diff)
        else:
            bitwise = False
            mismatches.append(f"{rel}: binary digest mismatch {hashes_a[rel]} != {hashes_b[rel]}")
            max_diff = math.inf

    if not compared:
        return DeterminismComparison(
            passed=False,
            bitwise_identical=False,
            compared_files=[],
            max_abs_diff=math.inf,
            mismatches=["no comparable output files or stdout JSON summaries found"],
            file_hashes_a={},
            file_hashes_b={},
        )

    return DeterminismComparison(
        passed=bitwise and not mismatches,
        bitwise_identical=bitwise,
        compared_files=compared,
        max_abs_diff=max_diff,
        mismatches=mismatches[:50],
        file_hashes_a=hashes_a,
        file_hashes_b=hashes_b,
    )


def build_case_env(
    *,
    hmax: str,
    steps: int,
    dt: str,
    gpu_strategy: str,
    deterministic: bool,
    base_env: dict[str, str] | None = None,
) -> dict[str, str]:
    env = dict(os.environ if base_env is None else base_env)
    env["FEM_CASE_DEVICE"] = "gpu"
    env["FEM_CASE_HMAX"] = hmax
    env["FEM_CASE_STEPS"] = str(steps)
    env["FEM_CASE_DT"] = dt
    env["FEM_CASE_GPU_STRATEGY"] = gpu_strategy
    env["FULLMAG_FEM_DEMAG_CUDSS_DETERMINISTIC"] = "1" if deterministic else "0"
    return env


def _run_once(
    fullmag_bin: str,
    script: Path,
    out_dir: Path,
    env: dict[str, str],
) -> tuple[dict[str, Any] | None, str]:
    out_dir.mkdir(parents=True, exist_ok=True)
    cmd = [
        fullmag_bin,
        str(script),
        "--backend",
        "fem",
        "--headless",
        "--json",
        "--output-dir",
        str(out_dir),
    ]
    proc = subprocess.run(cmd, env=env, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise RuntimeError(
            f"command {' '.join(cmd)} failed (rc={proc.returncode}):\n{proc.stderr[-2000:]}"
        )
    stdout = proc.stdout.strip()
    parsed: dict[str, Any] | None = None
    if stdout:
        try:
            parsed = json.loads(stdout)
        except json.JSONDecodeError:
            parsed = None
    return parsed, proc.stderr


def _resolve_artifact_dir(stdout_json: dict[str, Any] | None, fallback: Path) -> Path:
    if isinstance(stdout_json, dict):
        raw = stdout_json.get("artifact_dir")
        if isinstance(raw, str) and raw.strip():
            return Path(raw)
    return fallback


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fullmag-bin", default="fullmag-bin")
    parser.add_argument(
        "--script",
        type=Path,
        default=Path("scripts/benchmarks/fem_memory_transfer_case.py"),
    )
    parser.add_argument("--steps", type=int, default=110)
    parser.add_argument("--hmax", default="4e-9")
    parser.add_argument("--dt", default="2e-14")
    parser.add_argument("--gpu-strategy", default="cudss")
    parser.add_argument("--deterministic", action=argparse.BooleanOptionalAction, default=True)
    parser.add_argument("--out-dir", type=Path, default=None)
    args = parser.parse_args(argv)

    env = build_case_env(
        hmax=args.hmax,
        steps=args.steps,
        dt=args.dt,
        gpu_strategy=args.gpu_strategy,
        deterministic=args.deterministic,
    )

    if args.out_dir is not None:
        root = args.out_dir
        root.mkdir(parents=True, exist_ok=True)
        run_a, run_b = root / "run_a", root / "run_b"
        json_a, err_a = _run_once(args.fullmag_bin, args.script, run_a, env)
        json_b, err_b = _run_once(args.fullmag_bin, args.script, run_b, env)
        dir_a = _resolve_artifact_dir(json_a, run_a)
        dir_b = _resolve_artifact_dir(json_b, run_b)
        comp = compare_run_outputs(dir_a, dir_b, stdout_json_a=json_a, stdout_json_b=json_b)
    else:
        with tempfile.TemporaryDirectory(prefix="fullmag-cudss-det-") as tmp:
            root = Path(tmp)
            run_a, run_b = root / "run_a", root / "run_b"
            json_a, err_a = _run_once(args.fullmag_bin, args.script, run_a, env)
            json_b, err_b = _run_once(args.fullmag_bin, args.script, run_b, env)
            dir_a = _resolve_artifact_dir(json_a, run_a)
            dir_b = _resolve_artifact_dir(json_b, run_b)
            comp = compare_run_outputs(dir_a, dir_b, stdout_json_a=json_a, stdout_json_b=json_b)

    report = {
        "steps": args.steps,
        "hmax": args.hmax,
        "gpu_strategy": args.gpu_strategy,
        "deterministic": args.deterministic,
        "cudss_det_logged_a": "deterministic=1" in err_a,
        "cudss_det_logged_b": "deterministic=1" in err_b,
        **asdict(comp),
    }
    print(json.dumps(report, indent=2))
    return 0 if comp.passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
