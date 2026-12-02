#!/usr/bin/env python3
"""Phase-2 Fullmag benchmark runner (FDM CPU, FEM GPU, FEM CPU, and 100 ps Parity).

Runs inside the Docker DEV backend container using isolated per-trial
directories, strict provenance validation, genuine StageAutosave t=0 parsing
(failing closed when absent), and validated in-process FDM GPU ABI merging.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import math
import os
import re
import secrets
import shutil
import statistics
import struct
import subprocess
import tempfile
import time
import zlib
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any


SCRIPT_ROOT = Path(__file__).resolve().parent
SCRIPT_PATH = Path(__file__).resolve()
DEFAULT_BASE_DIR = Path(os.environ.get("FULLMAG_BENCH_BASE_DIR", "/state/runs/docker-all/mumax3-bench"))
DEFAULT_FULLMAG_BIN = os.environ.get("FULLMAG_BIN", "/opt/fullmag/package/bin/fullmag-bin")

DT_BENCH = 3.4e-14
ABI_EXPECTED_SCHEMA = "fullmag.fdm_gpu_abi_benchmark.v2"
ABI_EXPECTED_KERNEL_KIND = "newell_2d_exact_plus_asymptotic"

FORBIDDEN_DIR_ROOTS = (
    Path("/"),
    Path("/build"),
    Path("/state"),
    Path("/opt/fullmag"),
)

BASE_ENV = {
    "FULLMAG_API_PORT": "0",
    "FULLMAG_DISABLE_PREVIEW_3D": "1",
    "FULLMAG_DISABLE_PREVIEW_2D": "1",
    "FULLMAG_DISABLE_LIVE_MAGNETIZATION": "1",
    "FULLMAG_ARTIFACT_FIELD_STORAGE": "zarr",
}

PARITY_CASES = [
    ("parity_fdm_gpu_fp32", "fdm", True, 180.0),
    ("parity_fdm_gpu_fp64", "fdm", True, 180.0),
    ("parity_fdm_cpu_fp64", "fdm", False, 180.0),
    ("parity_fem_gpu_fp64", "fem", True, 180.0),
    ("parity_fem_cpu_fp64", "fem", False, 360.0),
]


@dataclass(frozen=True)
class RunnerConfig:
    base_dir: Path
    trial_id: str
    trial_dir: Path
    scripts_dir: Path
    parity_scripts_dir: Path
    parity_out_dir: Path
    telemetry_dir: Path
    tmp_root: Path
    abi_json: Path
    out_json: Path
    fullmag_bin: str
    commit: str
    allow_resume: bool = False
    reuse_parity: bool = False
    merge_existing: bool = False


def validate_managed_dir(path: Path, *, label: str) -> Path:
    resolved = path.expanduser().resolve()
    script_resolved = SCRIPT_ROOT.resolve()
    for root in FORBIDDEN_DIR_ROOTS:
        if resolved == root:
            raise ValueError(f"{label} points to forbidden system root {resolved}")
        if label == "tmp_root" and str(resolved).startswith("/build/"):
            raise ValueError(f"{label} must not live under /build: {resolved}")
    if resolved == script_resolved or resolved in script_resolved.parents:
        raise ValueError(f"{label} points to source tree or ancestor: {resolved}")
    return path


def _sha256_file(path: Path | str) -> str:
    p = Path(path)
    if not p.is_file():
        return "missing"
    h = hashlib.sha256()
    with p.open("rb") as handle:
        while True:
            chunk = handle.read(1024 * 1024)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def _detect_git_commit() -> str:
    for probe in (SCRIPT_ROOT, Path("/opt/fullmag/source")):
        if not probe.exists():
            continue
        res = subprocess.run(
            ["git", "-C", str(probe), "rev-parse", "HEAD"],
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode == 0 and res.stdout.strip():
            return res.stdout.strip()
    for env_key in ("FULLMAG_GIT_COMMIT", "FULLMAG_COMMIT"):
        val = os.environ.get(env_key, "").strip()
        if val:
            return val
    return "unknown"


def _detect_git_dirty() -> bool | None:
    for probe in (SCRIPT_ROOT, Path("/opt/fullmag/source")):
        if not probe.exists():
            continue
        res = subprocess.run(
            ["git", "-C", str(probe), "status", "--porcelain"],
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode == 0:
            return bool(res.stdout.strip())
    return None


def _detect_shared_libs(fullmag_bin: str) -> dict[str, str]:
    libs: dict[str, str] = {}
    candidates = [
        Path("/opt/fullmag/package/lib/libfullmag_fdm.so"),
        Path("/opt/fullmag/package/lib/libfullmag_fem.so"),
    ]
    bin_path = Path(fullmag_bin)
    if bin_path.is_file():
        res = subprocess.run(["ldd", str(bin_path)], capture_output=True, text=True, check=False)
        if res.returncode == 0:
            for line in res.stdout.splitlines():
                if "libfullmag_" in line and "=>" in line:
                    rhs = line.split("=>", 1)[1].strip().split()[0]
                    if rhs.startswith("/"):
                        candidates.append(Path(rhs))
    seen: set[Path] = set()
    for p in candidates:
        rp = p.resolve() if p.exists() else p
        if rp in seen:
            continue
        seen.add(rp)
        if p.is_file():
            libs[str(p)] = _sha256_file(p)
    return libs


def read_cpu_container_limit() -> dict[str, Any]:
    cgroup_raw = None
    vcpu_quota: float | None = None
    cgroup_path = Path("/sys/fs/cgroup/cpu.max")
    if cgroup_path.is_file():
        cgroup_raw = cgroup_path.read_text(encoding="utf-8").strip()
        parts = cgroup_raw.split()
        if len(parts) == 2 and parts[0] != "max":
            try:
                quota = int(parts[0])
                period = int(parts[1])
                if period > 0:
                    vcpu_quota = quota / period
            except ValueError:
                pass
    fullmag_threads = os.environ.get("FULLMAG_CPU_THREADS")
    omp_threads = os.environ.get("OMP_NUM_THREADS")
    host_cpus = os.cpu_count()
    parts_lbl: list[str] = []
    if vcpu_quota is not None:
        v_str = f"{vcpu_quota:.0f}" if abs(vcpu_quota - round(vcpu_quota)) < 1e-6 else f"{vcpu_quota:.2f}"
        parts_lbl.append(f"{v_str} vCPU (cgroup)")
    if fullmag_threads or omp_threads:
        parts_lbl.append(f"FULLMAG_CPU_THREADS={fullmag_threads or '?'}, OMP_NUM_THREADS={omp_threads or '?'}")
    return {
        "cgroup_cpu_max": cgroup_raw,
        "vcpu_quota": vcpu_quota,
        "host_cpu_count": host_cpus,
        "fullmag_cpu_threads": int(fullmag_threads) if fullmag_threads and fullmag_threads.isdigit() else fullmag_threads,
        "omp_num_threads": int(omp_threads) if omp_threads and omp_threads.isdigit() else omp_threads,
        "label": "; ".join(parts_lbl) if parts_lbl else f"host={host_cpus} CPUs",
    }


def _collect_script_hashes(scripts_dir: Path, parity_scripts_dir: Path) -> dict[str, str]:
    out: dict[str, str] = {"run_fullmag_suite.py": _sha256_file(SCRIPT_PATH)}
    for p in (scripts_dir / "bench_fdm_case.py", scripts_dir / "bench_fem_case.py"):
        if p.is_file():
            out[p.name] = _sha256_file(p)
    for name, _, _, _ in PARITY_CASES:
        p = parity_scripts_dir / f"{name}.py"
        if p.is_file():
            out[f"parity/{p.name}"] = _sha256_file(p)
    return out


def check_gpu0_idle() -> dict[str, Any]:
    res = subprocess.run(
        [
            "nvidia-smi",
            "--query-gpu=index,name,utilization.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ],
        capture_output=True,
        text=True,
        check=True,
    )
    gpus = []
    for line in res.stdout.strip().splitlines():
        parts = [p.strip() for p in line.split(",")]
        if len(parts) >= 5:
            gpus.append({
                "index": int(parts[0]),
                "name": parts[1],
                "util_pct": float(parts[2]),
                "mem_used_mib": float(parts[3]),
                "mem_total_mib": float(parts[4]),
            })
    gpu0 = next((g for g in gpus if g["index"] == 0), None)
    if gpu0 is None:
        raise RuntimeError("GPU 0 not visible to nvidia-smi")
    return {"gpu0": gpu0, "all_gpus": gpus}


def parse_json_tail(stdout: str) -> dict[str, Any] | None:
    idx = stdout.rfind("\n{")
    if idx == -1 and stdout.lstrip().startswith("{"):
        idx = 0
    if idx == -1:
        return None
    try:
        return json.loads(stdout[idx:])
    except json.JSONDecodeError:
        return None


def parse_solver_steps(csv_path: Path, dt_expected: float) -> dict[str, Any]:
    if not csv_path.is_file():
        return {"rows": 0}
    all_rows: list[dict[str, str]] = []
    with csv_path.open(newline="", encoding="utf-8") as handle:
        for row in csv.DictReader(handle):
            all_rows.append(row)
    if not all_rows:
        return {"rows": 0}

    steps_int = []
    for row in all_rows:
        try:
            steps_int.append(int(row["step"]))
        except (KeyError, ValueError):
            pass
    max_step = max(steps_int) if steps_int else 0

    interior_ns: list[int] = []
    interior_rhs: list[int] = []
    interior_demag_iters: list[int] = []
    total_rhs = 0

    for row in all_rows:
        try:
            st = int(row["step"])
            dt_s = float(row["dt_s"])
            wall_ns = int(row["wall_time_ns"] or 0)
            rhs = int(row["rhs_evals"] or 0)
            demag_it = int(row["demag_iterations"] or 0)
        except (KeyError, ValueError):
            continue
        total_rhs += rhs
        if st >= 5 and st < max_step and dt_s >= 0.5 * dt_expected:
            interior_ns.append(wall_ns)
            if rhs > 0:
                interior_rhs.append(rhs)
            if demag_it >= 0:
                interior_demag_iters.append(demag_it)

    nonzero_interior = [x for x in interior_ns if x > 0]
    med_ns = statistics.median(nonzero_interior) if nonzero_interior else None
    p10_ns = None
    p90_ns = None
    trimmed_mean_ns = None
    if nonzero_interior and med_ns is not None:
        s_vals = sorted(nonzero_interior)
        p10_ns = s_vals[int(0.1 * (len(s_vals) - 1))]
        p90_ns = s_vals[int(0.9 * (len(s_vals) - 1))]
        trimmed = [x for x in nonzero_interior if x <= 5.0 * med_ns]
        trimmed_mean_ns = statistics.mean(trimmed) if trimmed else None

    return {
        "rows": len(all_rows),
        "max_step": max_step,
        "interior_count": len(interior_ns),
        "nonzero_interior_count": len(nonzero_interior),
        "median_wall_ns": med_ns,
        "p10_wall_ns": p10_ns,
        "p90_wall_ns": p90_ns,
        "trimmed_mean_wall_ns": trimmed_mean_ns,
        "total_rhs_evals_csv": total_rhs,
        "interior_rhs_per_step_median": statistics.median(interior_rhs) if interior_rhs else None,
        "demag_iterations_mean": statistics.mean(interior_demag_iters) if interior_demag_iters else None,
        "demag_iterations_max": max(interior_demag_iters) if interior_demag_iters else None,
        "demag_iterations_nonzero_steps": sum(1 for x in interior_demag_iters if x > 0),
    }


def run_one(
    cfg: RunnerConfig,
    *,
    case_id: str,
    script_path: Path,
    backend: str,
    env_overrides: dict[str, str],
    out_dir: Path | None,
    keep_out: bool,
    timeout_s: float = 180.0,
) -> dict[str, Any]:
    validate_managed_dir(cfg.tmp_root, label="tmp_root")
    cfg.tmp_root.mkdir(parents=True, exist_ok=True)
    if keep_out:
        if out_dir is None:
            raise ValueError("out_dir must be provided when keep_out=True")
        validate_managed_dir(out_dir, label="out_dir")
        if out_dir.exists():
            raise FileExistsError(f"Refusing to overwrite or remove pre-existing output directory: {out_dir}")
        out_dir.parent.mkdir(parents=True, exist_ok=True)
        run_context_cm = None
        actual_out_dir = out_dir
    else:
        run_context_cm = tempfile.TemporaryDirectory(prefix=f"{case_id}_", dir=cfg.tmp_root)
        actual_out_dir = Path(run_context_cm.name) / "run_out"

    env = dict(os.environ)
    env.update(BASE_ENV)
    env.update(env_overrides)

    cmd = [
        cfg.fullmag_bin,
        str(script_path),
        "--backend",
        backend,
        "--headless",
        "--json",
        "--output-dir",
        str(actual_out_dir),
    ]
    try:
        t0 = time.perf_counter()
        timed_out = False
        try:
            proc = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=timeout_s)
            rc = proc.returncode
            stdout = proc.stdout
            stderr = proc.stderr
        except subprocess.TimeoutExpired as exc:
            timed_out = True
            rc = -9
            stdout = (
                exc.stdout.decode("utf-8", errors="replace")
                if isinstance(exc.stdout, bytes)
                else (exc.stdout or "")
            )
            stderr = (
                exc.stderr.decode("utf-8", errors="replace")
                if isinstance(exc.stderr, bytes)
                else (exc.stderr or "")
            )
        wall_s = time.perf_counter() - t0

        telemetry_case_dir = cfg.telemetry_dir / case_id
        telemetry_case_dir.mkdir(parents=True, exist_ok=True)
        artifacts = actual_out_dir / "artifacts"
        meta_path = artifacts / "metadata.json"
        steps_path = artifacts / "solver_steps.csv"

        metadata: dict[str, Any] = {}
        if meta_path.is_file():
            metadata = json.loads(meta_path.read_text(encoding="utf-8"))
            slim_meta = {
                "execution_provenance": metadata.get("execution_provenance"),
                "runtime_threading": metadata.get("runtime_threading"),
                "mesh": (
                    {
                        k: v
                        for k, v in (metadata.get("mesh") or {}).items()
                        if k in ("node_count", "element_count", "boundary_face_count", "mesh_build_report")
                    }
                    if metadata.get("mesh")
                    else None
                ),
                "status": metadata.get("status"),
            }
            (telemetry_case_dir / "metadata_summary.json").write_text(
                json.dumps(slim_meta, indent=2), encoding="utf-8"
            )
        if steps_path.is_file():
            shutil.copy2(steps_path, telemetry_case_dir / "solver_steps.csv")
        (telemetry_case_dir / "stdout_tail.txt").write_text(
            "\n".join(stdout.splitlines()[-80:]), encoding="utf-8"
        )
        if stderr:
            (telemetry_case_dir / "stderr_tail.txt").write_text(
                "\n".join(stderr.splitlines()[-40:]), encoding="utf-8"
            )

        dt_expected = float(env_overrides.get("BENCH_DT", DT_BENCH))
        steps_summary = parse_solver_steps(steps_path, dt_expected) if steps_path.is_file() else {}
        json_tail = parse_json_tail(stdout)
    finally:
        if run_context_cm is not None:
            run_context_cm.cleanup()

    return {
        "case_id": case_id,
        "returncode": rc,
        "timed_out": timed_out,
        "wall_s": wall_s,
        "stdout_excerpt": "\n".join(stdout.splitlines()[-30:]),
        "stdout_full_head_fem": "\n".join(
            line
            for line in stdout.splitlines()
            if any(
                tok in line
                for tok in ("cuDSS", "Mesh part", "Mesh size:", "native FEM", "resolved_engine_id")
            )
        ),
        "stderr_excerpt": "\n".join(stderr.splitlines()[-20:]),
        "json_tail": json_tail,
        "metadata": metadata,
        "steps_summary": steps_summary,
    }


def save_results(cfg: RunnerConfig, payload: dict[str, Any]) -> None:
    cfg.out_json.parent.mkdir(parents=True, exist_ok=True)
    cfg.out_json.write_text(json.dumps(payload, indent=2), encoding="utf-8")


def run_fdm_cpu_sweep(cfg: RunnerConfig, payload: dict[str, Any]) -> list[dict[str, Any]]:
    sizes = [(32, 104), (64, 104), (128, 104), (256, 54)]
    records: list[dict[str, Any]] = []
    script = cfg.scripts_dir / "bench_fdm_case.py"
    for n, steps in sizes:
        if n == 256 and records and records[-1]["status"] == "ok" and records[-1]["wall_s"] > 20.0:
            steps = 24
        print(f"\n>>> [fdm_cpu_fp64] n={n} ({n*n} cells): steps={steps}", flush=True)
        rec = run_one(
            cfg,
            case_id=f"fdm_cpu_fp64_n{n}_s{steps}",
            script_path=script,
            backend="fdm",
            env_overrides={
                "BENCH_DEVICE": "cpu",
                "BENCH_PRECISION": "double",
                "BENCH_N": str(n),
                "BENCH_STEPS": str(steps),
                "BENCH_DT": str(DT_BENCH),
            },
            out_dir=None,
            keep_out=False,
            timeout_s=180.0,
        )
        if rec["returncode"] != 0:
            err = (rec["stderr_excerpt"] or rec["stdout_excerpt"])[-400:]
            records.append(
                {"n": n, "n_cells": n * n, "status": "failed", "reason": err, "wall_s": rec["wall_s"]}
            )
            payload["fdm_cpu_fp64"] = records
            save_results(cfg, payload)
            print(f"  FAILED [fdm_cpu_fp64] n={n}: {err}", flush=True)
            break

        ss = rec["steps_summary"]
        med_ns = ss.get("median_wall_ns")
        if not med_ns:
            records.append({"n": n, "n_cells": n * n, "status": "failed", "reason": "zero median_wall_ns"})
            payload["fdm_cpu_fp64"] = records
            save_results(cfg, payload)
            break
        ms_per_step = med_ns / 1e6
        evals_per_step = 2.0  # Heun
        throughput = (n * n * evals_per_step) / (med_ns / 1e9)
        prov = rec["metadata"].get("execution_provenance", {})
        out_rec = {
            "n": n,
            "n_cells": n * n,
            "status": "ok",
            "method": "solver_steps_csv_interior_median",
            "steps_requested": steps,
            "evals_per_step": 2,
            "wall_s": rec["wall_s"],
            "ms_per_step": ms_per_step,
            "p10_ms_per_step": ss["p10_wall_ns"] / 1e6,
            "p90_ms_per_step": ss["p90_wall_ns"] / 1e6,
            "trimmed_mean_ms_per_step": ss["trimmed_mean_wall_ns"] / 1e6,
            "cells_evals_per_s": throughput,
            "m_cells_evals_per_s": throughput / 1e6,
            "execution_engine": prov.get("execution_engine"),
            "resolved_cpu_threads": prov.get("resolved_cpu_threads"),
            "runtime_threading": rec["metadata"].get("runtime_threading"),
            "fallback_occurred": (prov.get("execution_resolution") or {}).get("fallback_occurred"),
        }
        records.append(out_rec)
        payload["fdm_cpu_fp64"] = records
        save_results(cfg, payload)
        print(
            f"  => [fdm_cpu_fp64] n={n}: {ms_per_step:.4f} ms/step (p10..p90 {out_rec['p10_ms_per_step']:.4f}..{out_rec['p90_ms_per_step']:.4f}), "
            f"{throughput/1e6:.3f} M cells*evals/s (wall={rec['wall_s']:.2f}s)",
            flush=True,
        )
    return records


def _extract_fem_mag_nodes(meta: dict[str, Any], head: str = "") -> int | None:
    report = meta.get("mesh", {}).get("mesh_build_report", {})
    sigs = report.get("magnetic_submesh_signatures")
    if isinstance(sigs, list) and sigs:
        return sum(int(item.get("node_count", 0)) for item in sigs)

    mesh_stats = report.get("mesh_statistics", {})
    if isinstance(mesh_stats, dict):
        def _scan_entries(items: list[Any]) -> int | None:
            for entry in items:
                if not isinstance(entry, dict):
                    continue
                if (
                    entry.get("marker") == 1
                    or entry.get("id") == "marker:1"
                    or entry.get("scope_id") == "part:marker:1"
                ) and "node_count" in entry:
                    return int(entry["node_count"])
            return None

        for val in mesh_stats.values():
            if isinstance(val, list):
                found = _scan_entries(val)
                if found is not None:
                    return found
            elif isinstance(val, dict):
                for subval in val.values():
                    if isinstance(subval, list):
                        found = _scan_entries(subval)
                        if found is not None:
                            return found

    if head:
        m = re.search(r"Mesh part film:\s+\d+\s+volume cells,\s+(\d+)\s+nodes", head)
        if m:
            return int(m.group(1))
    return None


def _resolve_fem_demag_backend(prov: dict[str, Any], head: str = "") -> tuple[str, dict[str, Any] | None]:
    poisson = prov.get("fem_poisson_demag") or {}
    resolved_solver = poisson.get("resolved_linear_solver")
    if resolved_solver == "cudss_direct":
        demag_backend = "cuDSS_direct"
    elif resolved_solver:
        demag_backend = str(resolved_solver)
    elif poisson.get("linear_solver"):
        demag_backend = f"{poisson['linear_solver']}+{poisson.get('preconditioner') or 'none'}"
    else:
        demag_backend = "hypre_CG_AMG"

    cudss_info = None
    if head:
        cudss_m = re.search(
            r"cuDSS direct solve.*?rows=(\d+).*?analysis_ms=([\d.]+)\s+factorization_ms=([\d.]+)",
            head,
        )
        if cudss_m:
            demag_backend = "cuDSS_direct"
            cudss_info = {
                "rows": int(cudss_m.group(1)),
                "analysis_ms": float(cudss_m.group(2)),
                "factorization_ms": float(cudss_m.group(3)),
            }
    return demag_backend, cudss_info


def extract_fem_info(rec: dict[str, Any]) -> dict[str, Any]:
    meta = rec.get("metadata", {})
    mesh = meta.get("mesh", {})
    prov = meta.get("execution_provenance", {})
    head = rec.get("stdout_full_head_fem", "")
    n_total = mesh.get("node_count")
    n_elems = mesh.get("element_count")
    n_mag = _extract_fem_mag_nodes(meta, head)
    if n_total is None:
        m = re.search(r"Mesh size:\s+(\d+)\s+nodes,\s+(\d+)\s+elements", head)
        if m:
            n_total = int(m.group(1))
            n_elems = int(m.group(2))

    poisson = prov.get("fem_poisson_demag") or {}
    demag_backend, cudss_info = _resolve_fem_demag_backend(prov, head)

    gpu_rcpt = prov.get("fem_gpu_execution_receipt") or {}
    cpu_rcpt = prov.get("fem_cpu_execution_receipt") or {}
    rcpt = gpu_rcpt or cpu_rcpt
    return {
        "n_mag_nodes": n_mag,
        "n_total_nodes": n_total,
        "n_elements": n_elems,
        "demag_backend": demag_backend,
        "cudss_info": cudss_info,
        "poisson_actual_iterations": poisson.get("actual_iterations"),
        "poisson_true_dof_count": poisson.get("potential_true_dof_count"),
        "execution_engine": prov.get("execution_engine"),
        "device_name": prov.get("device_name"),
        "precision": prov.get("precision"),
        "fallback_count": rcpt.get("fallback_count"),
        "fallback_occurred": (prov.get("execution_resolution") or {}).get("fallback_occurred"),
        "hot_loop_compute_d2h_bytes": gpu_rcpt.get("hot_loop_compute_d2h_bytes"),
        "hot_loop_compute_host_sync_count": gpu_rcpt.get("hot_loop_compute_host_sync_count"),
        "runtime_threading": meta.get("runtime_threading"),
    }


def run_fem_sweep(cfg: RunnerConfig, device: str, payload: dict[str, Any]) -> list[dict[str, Any]]:
    if device == "gpu":
        schedule = [(64, 104), (128, 104), (256, 104), (512, 54), (768, 34)]
        lane_key = "fem_gpu_fp64"
    else:
        schedule = [(64, 54), (128, 54), (256, 24)]
        lane_key = "fem_cpu_fp64"

    script = cfg.scripts_dir / "bench_fem_case.py"
    records: list[dict[str, Any]] = []
    for l_nm, steps in schedule:
        if device == "gpu" and l_nm == 768:
            prev = records[-1] if records else None
            if not prev or prev["status"] != "ok" or prev["wall_s"] > 45.0:
                records.append({
                    "l_nm": l_nm,
                    "status": "skipped",
                    "reason": (
                        f"L=512nm status={prev['status'] if prev else 'none'} "
                        f"wall={prev.get('wall_s') if prev else None}s > 45s budget"
                    ),
                })
                payload[lane_key] = records
                save_results(cfg, payload)
                print(f"  SKIPPED [{lane_key}] L={l_nm}nm: L=512nm exceeded 45s budget", flush=True)
                continue
        if device == "cpu" and l_nm == 256:
            prev = records[-1] if records else None
            if not prev or prev["status"] != "ok" or prev["wall_s"] > 60.0:
                records.append({
                    "l_nm": l_nm,
                    "status": "skipped",
                    "reason": (
                        f"L=128nm status={prev['status'] if prev else 'none'} "
                        f"wall={prev.get('wall_s') if prev else None}s > 60s budget"
                    ),
                })
                payload[lane_key] = records
                save_results(cfg, payload)
                print(f"  SKIPPED [{lane_key}] L={l_nm}nm: L=128nm exceeded 60s budget", flush=True)
                continue

        print(f"\n>>> [{lane_key}] L={l_nm}nm x {l_nm}nm x 4nm (h=4nm swept_prism): steps={steps}", flush=True)
        env = {"BENCH_DEVICE": device, "BENCH_L_NM": str(l_nm), "BENCH_STEPS": str(steps), "BENCH_DT": str(DT_BENCH)}
        if device == "gpu":
            env["CUDA_VISIBLE_DEVICES"] = "0"
        rec = run_one(
            cfg,
            case_id=f"{lane_key}_L{l_nm}_s{steps}",
            script_path=script,
            backend="fem",
            env_overrides=env,
            out_dir=None,
            keep_out=False,
            timeout_s=180.0,
        )
        if rec["returncode"] != 0:
            err = (rec["stderr_excerpt"] or rec["stdout_excerpt"])[-400:]
            records.append({
                "l_nm": l_nm,
                "status": "failed",
                "reason": err,
                "timed_out": rec["timed_out"],
                "wall_s": rec["wall_s"],
            })
            payload[lane_key] = records
            save_results(cfg, payload)
            print(f"  FAILED [{lane_key}] L={l_nm}nm: {err}", flush=True)
            break

        ss = rec["steps_summary"]
        info = extract_fem_info(rec)
        if device == "gpu" and (info["fallback_occurred"] or (info["fallback_count"] or 0) > 0):
            raise RuntimeError(
                f"GPU lane {lane_key} L={l_nm}nm reported CPU fallback: {info}"
            )
        med_ns = ss.get("median_wall_ns")
        if not med_ns or not info["n_mag_nodes"] or not info["n_total_nodes"]:
            reason = (
                f"missing step timing or node counts "
                f"(med_ns={med_ns}, n_mag_nodes={info['n_mag_nodes']}, "
                f"n_total_nodes={info['n_total_nodes']}, demag={info['demag_backend']})"
            )
            print(f"  FAILED [{lane_key}] L={l_nm}nm: {reason}", flush=True)
            records.append({"l_nm": l_nm, "status": "failed", "reason": reason})
            payload[lane_key] = records
            save_results(cfg, payload)
            break

        evals_per_step = float(ss.get("interior_rhs_per_step_median") or 2.0)
        ms_per_step = med_ns / 1e6
        tp_mag = (info["n_mag_nodes"] * evals_per_step) / (med_ns / 1e9)
        tp_tot = (info["n_total_nodes"] * evals_per_step) / (med_ns / 1e9)
        out_rec = {
            "l_nm": l_nm,
            "n_mag_nodes": info["n_mag_nodes"],
            "n_total_nodes": info["n_total_nodes"],
            "n_elements": info["n_elements"],
            "status": "ok",
            "method": "solver_steps_csv_interior_median",
            "steps_requested": steps,
            "evals_per_step": evals_per_step,
            "wall_s": rec["wall_s"],
            "ms_per_step": ms_per_step,
            "p10_ms_per_step": ss["p10_wall_ns"] / 1e6,
            "p90_ms_per_step": ss["p90_wall_ns"] / 1e6,
            "trimmed_mean_ms_per_step": ss["trimmed_mean_wall_ns"] / 1e6,
            "mag_nodes_evals_per_s": tp_mag,
            "m_mag_nodes_evals_per_s": tp_mag / 1e6,
            "total_nodes_evals_per_s": tp_tot,
            "m_total_nodes_evals_per_s": tp_tot / 1e6,
            "demag_iterations_mean": ss.get("demag_iterations_mean"),
            "demag_iterations_max": ss.get("demag_iterations_max"),
            "demag_backend": info["demag_backend"],
            "cudss_info": info["cudss_info"],
            "provenance": info,
        }
        records.append(out_rec)
        payload[lane_key] = records
        save_results(cfg, payload)
        print(
            f"  => [{lane_key}] L={l_nm}nm: N_mag={info['n_mag_nodes']}, N_tot={info['n_total_nodes']}, "
            f"{ms_per_step:.3f} ms/step, {tp_mag/1e6:.3f} M mag-nodes*evals/s, "
            f"demag={info['demag_backend']} (iters={ss.get('demag_iterations_mean')}), wall={rec['wall_s']:.2f}s",
            flush=True,
        )
    return records


_PARITY_COL_ALIASES: dict[str, str] = {
    "step": "step",
    "t": "time",
    "time": "time",
    "mx": "mx",
    "my": "my",
    "mz": "mz",
    "e_ex": "E_ex",
    "e_demag": "E_demag",
    "e_ext": "E_ext",
    "e_drive": "E_drive",
    "e_ani": "E_ani",
    "e_dmi": "E_dmi",
    "e_total": "E_total",
}


def parse_parity_table_txt(path: Path) -> list[dict[str, float]]:
    """Parse StageAutosave TXT output into standardized parity row dicts."""
    rows: list[dict[str, float]] = []
    with path.open(newline="", encoding="utf-8") as handle:
        reader = csv.DictReader(handle, delimiter="\t")
        if not reader.fieldnames:
            return rows
        for raw in reader:
            item: dict[str, float] = {}
            for col, val in raw.items():
                if col is None or val is None or val == "":
                    continue
                norm = col.split("[")[0].split(" (")[0].lstrip("# ").strip()
                mapped = _PARITY_COL_ALIASES.get(norm) or _PARITY_COL_ALIASES.get(norm.lower())
                if mapped is None:
                    continue
                item[mapped] = float(val)
            if "coordinate" in raw and "time" not in item and raw.get("clock_kind") == "physical_time":
                item["time"] = float(raw["coordinate"])
            if "time" in item:
                rows.append(item)
    return rows


def parse_parity_table_zarr(table_dir: Path) -> list[dict[str, float]]:
    """Parse uncompressed or zlib StageAutosave Zarr v2 float64 table into parity row dicts."""
    zarray = json.loads((table_dir / ".zarray").read_text(encoding="utf-8"))
    zattrs = json.loads((table_dir / ".zattrs").read_text(encoding="utf-8"))
    shape = list(zarray.get("shape") or [])
    chunks = list(zarray.get("chunks") or [])
    dtype = str(zarray.get("dtype", "<f8"))
    if len(shape) != 2 or len(chunks) != 2:
        raise ValueError(f"Unsupported Zarr table shape/chunks in {table_dir}: {shape!r} / {chunks!r}")
    n_rows, n_cols = int(shape[0]), int(shape[1])
    chunk_rows, chunk_cols = int(chunks[0]), int(chunks[1])
    if chunk_cols < n_cols:
        raise ValueError(f"Unsupported split-column Zarr table chunks {chunks!r} for shape {shape!r}")
    if dtype not in {"<f8", ">f8"}:
        raise ValueError(f"Unsupported Zarr table dtype {dtype!r} in {table_dir}")
    endian = "<" if dtype.startswith("<") else ">"
    sep = str(zarray.get("dimension_separator", "."))
    compressor = zarray.get("compressor")
    quantities = [str(q) for q in (zattrs.get("quantities") or [])]
    if len(quantities) != n_cols:
        raise ValueError(f"Zarr quantities length {len(quantities)} != {n_cols} in {table_dir}")

    mapped_cols = [
        _PARITY_COL_ALIASES.get(q) or _PARITY_COL_ALIASES.get(q.lower())
        for q in quantities
    ]
    rows: list[dict[str, float]] = []
    n_row_chunks = math.ceil(n_rows / chunk_rows) if n_rows > 0 and chunk_rows > 0 else 0
    for c_idx in range(n_row_chunks):
        cpath = table_dir / f"{c_idx}{sep}0"
        if not cpath.is_file():
            continue
        raw = cpath.read_bytes()
        if compressor is not None:
            comp_id = compressor.get("id") if isinstance(compressor, dict) else None
            if comp_id != "zlib":
                raise ValueError(f"Unsupported Zarr table compressor {compressor!r} in {table_dir}")
            raw = zlib.decompress(raw)
        if len(raw) % (8 * chunk_cols) != 0:
            raise ValueError(f"Corrupt Zarr table chunk byte size {len(raw)} in {cpath}")
        avail_rows = len(raw) // (8 * chunk_cols)
        take_rows = min(avail_rows, n_rows - len(rows))
        unpack_fmt = f"{endian}{n_cols}d"
        row_stride = chunk_cols * 8
        row_bytes = n_cols * 8
        for r_idx in range(take_rows):
            base = r_idx * row_stride
            vals = struct.unpack(unpack_fmt, raw[base : base + row_bytes])
            item = {col: float(val) for col, val in zip(mapped_cols, vals) if col is not None}
            if "time" in item:
                rows.append(item)
    return rows


def load_aligned_parity_series(
    *,
    name: str,
    zarr_dir: Path,
) -> dict[str, Any]:
    """Load parity rows with genuine measured t=0 when present, or fail-closed t0_available=False."""
    parity_zarr_stages = zarr_dir / "artifacts" / "parity_table.zarr" / "stages"
    parity_txt = zarr_dir / "artifacts" / "parity_table.txt"
    scalars_csv = zarr_dir / "artifacts" / "scalars.csv"

    rows: list[dict[str, float]] = []
    source = "scalars.csv"
    if parity_zarr_stages.is_dir():
        for stage_dir in sorted(p for p in parity_zarr_stages.iterdir() if p.is_dir()):
            table_dir = stage_dir / "table"
            if (table_dir / ".zarray").is_file() and (table_dir / ".zattrs").is_file():
                z_rows = parse_parity_table_zarr(table_dir)
                if z_rows:
                    rows = z_rows
                    source = "parity_table.zarr"
                    break

    if not rows and parity_txt.is_file():
        txt_rows = parse_parity_table_txt(parity_txt)
        if txt_rows:
            rows = txt_rows
            source = "parity_table.txt"

    if not rows and scalars_csv.is_file():
        with scalars_csv.open(newline="", encoding="utf-8") as handle:
            for r in csv.DictReader(handle):
                rows.append({k: float(v) for k, v in r.items()})

    if not rows:
        raise RuntimeError(f"{name}: neither parity_table.zarr, parity_table.txt, nor scalars.csv produced rows in {zarr_dir}")

    t0_candidate = min(rows, key=lambda r: abs(r["time"] - 0.0))
    t0_available = abs(t0_candidate["time"] - 0.0) <= 5e-15

    aligned: list[dict[str, float]] = []
    start_ps = 0 if t0_available else 1
    for t_ps in range(start_ps, 101):
        t_target = t_ps * 1e-12
        best = min(rows, key=lambda r: abs(r["time"] - t_target))
        if abs(best["time"] - t_target) > 5e-15:
            raise RuntimeError(f"{name}: missing measured timestamp near {t_ps} ps (closest {best['time']})")
        aligned.append(best)

    earliest = min(rows, key=lambda r: r["time"])
    return {
        "source": source,
        "raw_rows": rows,
        "aligned_rows": aligned,
        "t0_available": t0_available,
        "initial_E_demag_J": float(t0_candidate["E_demag"]) if t0_available else None,
        "earliest_measured_sample": {
            "step": earliest.get("step"),
            "time_s": float(earliest["time"]),
            "E_demag_J": float(earliest["E_demag"]),
            "E_total_J": float(earliest["E_total"]),
        },
    }


def _check_parity_reuse(
    *,
    zarr_dir: Path,
    script: Path,
    fullmag_bin: str,
    shared_libs: dict[str, str],
    commit: str,
) -> bool:
    prov_path = zarr_dir / "parity_provenance.json"
    meta_json = zarr_dir / "artifacts" / "metadata.json"
    steps_csv = zarr_dir / "artifacts" / "solver_steps.csv"
    if not (prov_path.is_file() and meta_json.is_file() and steps_csv.is_file()):
        return False
    saved = json.loads(prov_path.read_text(encoding="utf-8"))
    if saved.get("script_sha256") != _sha256_file(script):
        return False
    if saved.get("fullmag_bin_sha256") != _sha256_file(fullmag_bin):
        return False
    if saved.get("shared_libs_sha256") != shared_libs:
        return False
    if saved.get("git_commit") != commit:
        return False
    if saved.get("status") != "ok" or saved.get("fallback_occurred") is not False:
        return False
    if int(saved.get("solver_step_rows") or 0) < 1000:
        return False
    if abs(float(saved.get("endpoint_time_s") or 0.0) - 100e-12) > 5e-15:
        return False
    return True


def run_parity_suite(
    cfg: RunnerConfig,
    payload: dict[str, Any],
    *,
    shared_libs: dict[str, str],
) -> dict[str, Any]:
    parity_res: dict[str, Any] = {}
    fullmag_bin_sha = _sha256_file(cfg.fullmag_bin)

    for name, backend, is_gpu, timeout_s in PARITY_CASES:
        script = cfg.parity_scripts_dir / f"{name}.py"
        zarr_dir = cfg.parity_out_dir / f"{name}.zarr"
        meta_json = zarr_dir / "artifacts" / "metadata.json"

        reused = False
        if cfg.reuse_parity and _check_parity_reuse(
            zarr_dir=zarr_dir,
            script=script,
            fullmag_bin=cfg.fullmag_bin,
            shared_libs=shared_libs,
            commit=cfg.commit,
        ):
            print(f"\n>>> [parity] {name}: verified provenance match at {zarr_dir}, reusing", flush=True)
            wall_s = None
            rc = 0
            err = ""
            reused = True
        else:
            print(f"\n>>> [parity] Running {name} (100 ps, fix_dt=1e-13s, timeout={timeout_s}s)...", flush=True)
            env = {"CUDA_VISIBLE_DEVICES": "0"} if is_gpu else {}
            rec = run_one(
                cfg,
                case_id=name,
                script_path=script,
                backend=backend,
                env_overrides=env,
                out_dir=zarr_dir,
                keep_out=True,
                timeout_s=timeout_s,
            )
            wall_s = rec["wall_s"]
            rc = rec["returncode"]
            err = (rec["stderr_excerpt"] or rec["stdout_excerpt"])[-400:] if rc != 0 else ""

        if rc != 0 or not meta_json.is_file():
            parity_res[name] = {"status": "failed", "returncode": rc, "wall_s": wall_s, "reason": err}
            payload["parity_128nm"] = parity_res
            save_results(cfg, payload)
            print(f"  FAILED [parity] {name}: rc={rc} {err}", flush=True)
            continue

        loaded = load_aligned_parity_series(name=name, zarr_dir=zarr_dir)
        aligned = loaded["aligned_rows"]
        raw_rows = loaded["raw_rows"]
        steps_summary = parse_solver_steps(zarr_dir / "artifacts" / "solver_steps.csv", 1e-13)
        meta = json.loads(meta_json.read_text(encoding="utf-8"))
        prov = meta.get("execution_provenance", {})

        fallback_occurred = bool((prov.get("execution_resolution") or {}).get("fallback_occurred", False))
        if is_gpu and fallback_occurred:
            raise RuntimeError(f"Parity GPU run {name} unexpectedly fell back to CPU")

        if not reused:
            (zarr_dir / "parity_provenance.json").write_text(
                json.dumps(
                    {
                        "schema": "fullmag.parity_run_provenance.v1",
                        "case": name,
                        "status": "ok",
                        "script_sha256": _sha256_file(script),
                        "fullmag_bin_sha256": fullmag_bin_sha,
                        "shared_libs_sha256": shared_libs,
                        "git_commit": cfg.commit,
                        "fallback_occurred": fallback_occurred,
                        "solver_step_rows": int(steps_summary.get("rows") or 0),
                        "endpoint_time_s": float(aligned[-1]["time"]),
                        "t0_available": loaded["t0_available"],
                        "table_source": loaded["source"],
                    },
                    indent=2,
                ),
                encoding="utf-8",
            )

        fem_nodes = None
        if backend == "fem":
            fem_demag_backend, _ = _resolve_fem_demag_backend(prov)
            fem_nodes = {
                "n_total_nodes": meta.get("mesh", {}).get("node_count"),
                "n_elements": meta.get("mesh", {}).get("element_count"),
                "n_mag_nodes": _extract_fem_mag_nodes(meta),
                "demag_backend": fem_demag_backend,
            }

        parity_res[name] = {
            "status": "ok",
            "wall_s": wall_s,
            "reused": reused,
            "table_source": loaded["source"],
            "raw_row_count": len(raw_rows),
            "aligned_row_count": len(aligned),
            "t0_available": loaded["t0_available"],
            "initial_E_demag_J": loaded["initial_E_demag_J"],
            "earliest_measured_sample": loaded["earliest_measured_sample"],
            "zarr_dir": str(zarr_dir),
            "execution_engine": prov.get("execution_engine"),
            "device_name": prov.get("device_name"),
            "precision": prov.get("precision"),
            "fem_nodes": fem_nodes,
            "steps_summary": steps_summary,
            "aligned_rows": aligned,
            "final": aligned[-1],
        }
        payload["parity_128nm"] = parity_res
        save_results(cfg, payload)
        f = aligned[-1]
        print(
            f"  => [parity] {name} ({loaded['source']}, t0={loaded['t0_available']}): "
            f"m(100ps)=({f['mx']:.6f}, {f['my']:.6f}, {f['mz']:.6f}) "
            f"E_tot={f['E_total']:.6e} J (rows={len(raw_rows)}, wall={wall_s})",
            flush=True,
        )
    return parity_res


def validate_abi_results(
    abi_data: dict[str, Any],
    *,
    expected_commit: str | None = None,
    expected_lib_sha256: str | None = None,
) -> None:
    if abi_data.get("schema") != ABI_EXPECTED_SCHEMA:
        raise ValueError(
            f"ABI JSON schema {abi_data.get('schema')!r} != expected {ABI_EXPECTED_SCHEMA!r}"
        )
    if abi_data.get("demag_kernel_kind") != ABI_EXPECTED_KERNEL_KIND:
        raise ValueError(
            f"ABI demag_kernel_kind {abi_data.get('demag_kernel_kind')!r} != expected {ABI_EXPECTED_KERNEL_KIND!r}"
        )
    self_check = abi_data.get("self_check") or {}
    if self_check.get("passed") is not True:
        raise ValueError("ABI JSON self_check.passed must be True")

    prov = abi_data.get("provenance") or {}
    if expected_commit and expected_commit != "unknown" and prov.get("git_commit") not in (None, expected_commit):
        raise ValueError(f"ABI provenance commit mismatch: {prov.get('git_commit')!r} != {expected_commit!r}")
    if expected_lib_sha256 and expected_lib_sha256 != "missing" and prov.get("lib_sha256") != expected_lib_sha256:
        raise ValueError("ABI provenance lib_sha256 mismatch")

    for lane in ("fdm_gpu_fp32", "fdm_gpu_fp64"):
        rows = abi_data.get(lane) or []
        for r in rows:
            if r.get("status") != "ok":
                continue
            n = int(r["n"])
            expected_warmup = 20 if n <= 512 else 4
            if r.get("warmup_steps") != expected_warmup:
                raise ValueError(f"{lane} n={n} warmup_steps={r.get('warmup_steps')} != {expected_warmup}")
            if r.get("demag_kernel_kind") != ABI_EXPECTED_KERNEL_KIND:
                raise ValueError(f"{lane} n={n} missing Newell demag_kernel_kind")
            tel = r.get("telemetry") or {}
            exp_steps = int(tel.get("expected_step_count") or 0)
            if exp_steps <= 0 or tel.get("observed_step_count") != exp_steps:
                raise ValueError(f"{lane} n={n} invalid observed_step_count telemetry")
            if tel.get("direct_fused_field_rhs_launch_count") != 2 * exp_steps:
                raise ValueError(f"{lane} n={n} direct_fused_field_rhs_launch_count mismatch")
            if tel.get("step_fft_plan_creation_count") != 0 or tel.get("step_device_allocation_count") != 0:
                raise ValueError(f"{lane} n={n} unexpected FFT plan or allocation during steps")
            if tel.get("last_hot_loop_d2h_bytes") != 0 or tel.get("last_hot_loop_host_sync_count") != 0:
                raise ValueError(f"{lane} n={n} unexpected hot-loop D2H or host sync")


def _default_trial_id() -> str:
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    return f"{stamp}-p{os.getpid()}-{secrets.token_hex(3)}"


def build_config(args: argparse.Namespace) -> RunnerConfig:
    base_dir = validate_managed_dir(Path(args.base_dir), label="base_dir")
    trial_id = args.trial_id or _default_trial_id()
    trial_dir = validate_managed_dir(
        Path(args.trial_dir) if args.trial_dir is not None else (base_dir / "trials" / trial_id),
        label="trial_dir",
    )

    if args.scripts_dir is not None:
        scripts_dir = Path(args.scripts_dir)
    elif (SCRIPT_ROOT / "bench_fdm_case.py").is_file():
        scripts_dir = SCRIPT_ROOT
    else:
        scripts_dir = base_dir / "scripts"

    if args.parity_dir is not None:
        parity_scripts_dir = Path(args.parity_dir)
    elif (SCRIPT_ROOT / "parity" / "parity_fdm_gpu_fp32.py").is_file():
        parity_scripts_dir = SCRIPT_ROOT / "parity"
    else:
        parity_scripts_dir = base_dir / "parity"

    parity_out_dir = validate_managed_dir(
        Path(args.parity_out_dir) if args.parity_out_dir is not None else (trial_dir / "parity"),
        label="parity_out_dir",
    )
    telemetry_dir = validate_managed_dir(
        Path(args.telemetry_dir) if args.telemetry_dir is not None else (trial_dir / "telemetry"),
        label="telemetry_dir",
    )
    tmp_root = validate_managed_dir(
        Path(args.tmp_root) if args.tmp_root is not None else (trial_dir / "tmp"),
        label="tmp_root",
    )
    abi_json = Path(args.abi_json) if args.abi_json is not None else (base_dir / "fdm_gpu_abi_results.json")
    out_json = Path(args.out_json) if args.out_json is not None else (trial_dir / "fullmag_results.json")
    commit = args.commit if args.commit else _detect_git_commit()

    return RunnerConfig(
        base_dir=base_dir,
        trial_id=trial_id,
        trial_dir=trial_dir,
        scripts_dir=scripts_dir,
        parity_scripts_dir=parity_scripts_dir,
        parity_out_dir=parity_out_dir,
        telemetry_dir=telemetry_dir,
        tmp_root=tmp_root,
        abi_json=abi_json,
        out_json=out_json,
        fullmag_bin=args.fullmag_bin,
        commit=commit,
        allow_resume=bool(args.allow_resume),
        reuse_parity=bool(args.reuse_parity),
        merge_existing=bool(args.merge_existing),
    )


def build_initial_payload(
    cfg: RunnerConfig,
    *,
    phases: set[str],
    gpu0: dict[str, Any],
    existing: dict[str, Any],
    shared_libs: dict[str, str],
    fullmag_bin_sha: str,
    cpu_limit: dict[str, Any],
    abi_data: dict[str, Any] | None,
) -> dict[str, Any]:
    provenance = {
        "trial_id": cfg.trial_id,
        "created_utc": datetime.now(timezone.utc).isoformat(),
        "git_commit": cfg.commit,
        "git_dirty": _detect_git_dirty(),
        "fullmag_bin": cfg.fullmag_bin,
        "fullmag_bin_sha256": fullmag_bin_sha,
        "shared_libs_sha256": shared_libs,
        "script_sha256": _collect_script_hashes(cfg.scripts_dir, cfg.parity_scripts_dir),
        "cpu_container_limit": cpu_limit,
        "parameters": {
            "ms_a_per_m": 800_000.0,
            "aex_j_per_m": 13.0e-12,
            "alpha": 0.01,
            "cell_m": [4.0e-9, 4.0e-9, 4.0e-9],
            "dt_bench_s": DT_BENCH,
            "dt_parity_s": 1.0e-13,
        },
    }

    payload: dict[str, Any] = {
        "schema": "fullmag.mumax3-benchmark-suite.v3",
        "trial_id": cfg.trial_id,
        "commit": cfg.commit,
        "cargo_profile": "backend-dev",
        "container": os.environ.get("HOSTNAME"),
        "cpu_threads": os.environ.get("FULLMAG_CPU_THREADS"),
        "omp_num_threads": os.environ.get("OMP_NUM_THREADS"),
        "cpu_container_limit": cpu_limit,
        "dt_bench_s": DT_BENCH,
        "gpu0_initial": gpu0,
        "provenance": provenance,
    }

    if existing and cfg.merge_existing:
        ex_prov = existing.get("provenance") or {}
        if existing.get("commit") != cfg.commit:
            raise ValueError(f"--merge-existing commit mismatch: {existing.get('commit')!r} != {cfg.commit!r}")
        if ex_prov.get("fullmag_bin_sha256") != fullmag_bin_sha:
            raise ValueError("--merge-existing fullmag_bin_sha256 mismatch")

        if "fdm_gpu_fp32_cli_crosscheck" in existing:
            cli_rows = existing["fdm_gpu_fp32_cli_crosscheck"]
            for r in cli_rows:
                if r.get("method") != "step_count_differencing":
                    raise ValueError(
                        f"Refusing to preserve non-CLI row in fdm_gpu_fp32_cli_crosscheck: {r.get('method')!r}"
                    )
            payload["fdm_gpu_fp32_cli_crosscheck"] = cli_rows

        for key, phase_name in [
            ("fdm_cpu_fp64", "cpu"),
            ("fem_gpu_fp64", "fem"),
            ("fem_cpu_fp64", "fem"),
            ("parity_128nm", "parity"),
        ]:
            if phase_name not in phases and key in existing:
                payload[key] = existing[key]

    if abi_data is not None:
        fdm_lib_sha = next(
            (sha for p, sha in shared_libs.items() if Path(p).name == "libfullmag_fdm.so"),
            None,
        )
        validate_abi_results(
            abi_data,
            expected_commit=cfg.commit,
            expected_lib_sha256=fdm_lib_sha,
        )
        payload["fdm_gpu_fp32"] = abi_data.get("fdm_gpu_fp32", [])
        payload["fdm_gpu_fp64"] = abi_data.get("fdm_gpu_fp64", [])
        payload["fdm_gpu_abi_provenance"] = abi_data.get("provenance")
        payload["fdm_gpu_abi_self_check"] = abi_data.get("self_check")

    return payload


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--only", default="cpu,fem,parity", help="Comma-separated phases: cpu,fem,parity")
    parser.add_argument("--base-dir", default=str(DEFAULT_BASE_DIR))
    parser.add_argument("--trial-id", default=None)
    parser.add_argument("--trial-dir", default=None)
    parser.add_argument("--scripts-dir", default=None)
    parser.add_argument("--parity-dir", default=None)
    parser.add_argument("--parity-out-dir", default=None)
    parser.add_argument("--telemetry-dir", default=None)
    parser.add_argument("--tmp-root", default=None)
    parser.add_argument("--fullmag-bin", default=DEFAULT_FULLMAG_BIN)
    parser.add_argument("--abi-json", default=None)
    parser.add_argument("--out-json", default=None)
    parser.add_argument("--commit", default=None)
    parser.add_argument("--allow-resume", action="store_true")
    parser.add_argument("--reuse-parity", action="store_true")
    parser.add_argument("--merge-existing", action="store_true")
    args = parser.parse_args(argv)

    cfg = build_config(args)
    if cfg.out_json.exists() and not (cfg.allow_resume or cfg.merge_existing):
        raise FileExistsError(
            f"Refusing to overwrite existing {cfg.out_json}; use a fresh trial or pass --allow-resume/--merge-existing"
        )

    phases = {p.strip().lower() for p in args.only.split(",") if p.strip()}
    cfg.telemetry_dir.mkdir(parents=True, exist_ok=True)
    cfg.tmp_root.mkdir(parents=True, exist_ok=True)

    gpu_info = check_gpu0_idle()
    print(f"GPU check: {gpu_info['gpu0']}", flush=True)
    if gpu_info["gpu0"]["util_pct"] > 5.0:
        raise RuntimeError(f"GPU 0 is busy: util={gpu_info['gpu0']['util_pct']}%")

    existing: dict[str, Any] = {}
    if cfg.merge_existing and cfg.out_json.is_file():
        existing = json.loads(cfg.out_json.read_text(encoding="utf-8"))

    abi_data = json.loads(cfg.abi_json.read_text(encoding="utf-8")) if cfg.abi_json.is_file() else None
    shared_libs = _detect_shared_libs(cfg.fullmag_bin)
    fullmag_bin_sha = _sha256_file(cfg.fullmag_bin)
    cpu_limit = read_cpu_container_limit()

    payload = build_initial_payload(
        cfg,
        phases=phases,
        gpu0=gpu_info["gpu0"],
        existing=existing,
        shared_libs=shared_libs,
        fullmag_bin_sha=fullmag_bin_sha,
        cpu_limit=cpu_limit,
        abi_data=abi_data,
    )
    save_results(cfg, payload)

    if "cpu" in phases:
        run_fdm_cpu_sweep(cfg, payload)
    if "fem" in phases:
        run_fem_sweep(cfg, "gpu", payload)
        run_fem_sweep(cfg, "cpu", payload)
    if "parity" in phases:
        parity_res = run_parity_suite(cfg, payload, shared_libs=shared_libs)
        bad_parity = [
            f"{name}(status={(parity_res.get(name) or {}).get('status')!r}, t0={(parity_res.get(name) or {}).get('t0_available')!r})"
            for name, _, _, _ in PARITY_CASES
            if (parity_res.get(name) or {}).get("status") != "ok"
            or not (parity_res.get(name) or {}).get("t0_available")
        ]
        if bad_parity:
            print(f"ERROR: parity verification failed: {', '.join(bad_parity)}", file=sys.stderr, flush=True)
            return 1

    print("\nPHASE 2 SUITE COMPLETED CLEANLY.", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
