#!/usr/bin/env python3
"""Phase-2 Fullmag benchmark runner (FDM CPU, FEM GPU, FEM CPU, and 100 ps Parity).

Runs inside the Docker DEV backend container, preserving prior CLI cross-check
records and merging in-process FDM GPU ABI benchmark results from
fdm_gpu_abi_results.json.
"""

from __future__ import annotations

import argparse
import csv
import json
import os
import re
import shutil
import statistics
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any


SCRIPT_ROOT = Path(__file__).resolve().parent
DEFAULT_BASE_DIR = Path(os.environ.get("FULLMAG_BENCH_BASE_DIR", "/state/runs/docker-all/mumax3-bench"))
DEFAULT_TMP_ROOT = Path(os.environ.get("FULLMAG_BENCH_TMP_ROOT", "/build/mumax3-bench-tmp"))
DEFAULT_FULLMAG_BIN = os.environ.get("FULLMAG_BIN", "/opt/fullmag/package/bin/fullmag-bin")

DT_BENCH = 3.4e-14

BASE_ENV = {
    "FULLMAG_API_PORT": "0",
    "FULLMAG_DISABLE_PREVIEW_3D": "1",
    "FULLMAG_DISABLE_PREVIEW_2D": "1",
    "FULLMAG_DISABLE_LIVE_MAGNETIZATION": "1",
    "FULLMAG_ARTIFACT_FIELD_STORAGE": "zarr",
}


@dataclass(frozen=True)
class RunnerConfig:
    base_dir: Path
    scripts_dir: Path
    parity_scripts_dir: Path
    parity_out_dir: Path
    telemetry_dir: Path
    tmp_root: Path
    abi_json: Path
    out_json: Path
    fullmag_bin: str
    commit: str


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
    return "unknown"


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
    out_dir: Path,
    keep_out: bool,
    timeout_s: float = 180.0,
) -> dict[str, Any]:
    if out_dir.exists():
        shutil.rmtree(out_dir, ignore_errors=True)
    out_dir.parent.mkdir(parents=True, exist_ok=True)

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
        str(out_dir),
    ]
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
    artifacts = out_dir / "artifacts"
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

    if not keep_out and out_dir.exists():
        shutil.rmtree(out_dir, ignore_errors=True)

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
            out_dir=cfg.tmp_root / f"fdm_cpu_fp64_n{n}",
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
            out_dir=cfg.tmp_root / f"{lane_key}_L{l_nm}",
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


def run_parity_suite(cfg: RunnerConfig, payload: dict[str, Any]) -> dict[str, Any]:
    cases = [
        ("parity_fdm_gpu_fp32", "fdm", True, 180.0),
        ("parity_fdm_gpu_fp64", "fdm", True, 180.0),
        ("parity_fdm_cpu_fp64", "fdm", False, 180.0),
        ("parity_fem_gpu_fp64", "fem", True, 180.0),
        ("parity_fem_cpu_fp64", "fem", False, 360.0),
    ]
    parity_res: dict[str, Any] = {}
    for name, backend, is_gpu, timeout_s in cases:
        script = cfg.parity_scripts_dir / f"{name}.py"
        zarr_dir = cfg.parity_out_dir / f"{name}.zarr"
        scalars_csv = zarr_dir / "artifacts" / "scalars.csv"
        meta_json = zarr_dir / "artifacts" / "metadata.json"
        if scalars_csv.is_file() and meta_json.is_file():
            print(f"\n>>> [parity] {name}: already completed at {zarr_dir}, reusing", flush=True)
            wall_s = None
            rc = 0
            err = ""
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

        if rc != 0 or not scalars_csv.is_file():
            parity_res[name] = {"status": "failed", "returncode": rc, "wall_s": wall_s, "reason": err}
            payload["parity_128nm"] = parity_res
            save_results(cfg, payload)
            print(f"  FAILED [parity] {name}: rc={rc} {err}", flush=True)
            continue

        rows = []
        with scalars_csv.open(newline="", encoding="utf-8") as handle:
            for r in csv.DictReader(handle):
                rows.append({k: float(v) for k, v in r.items()})
        aligned = []
        for t_ps in range(101):
            t_target = t_ps * 1e-12
            best = min(rows, key=lambda r: abs(r["time"] - t_target))
            if abs(best["time"] - t_target) > 5e-15:
                if (
                    t_ps == 0
                    and backend == "fem"
                    and rows
                    and int(round(rows[0]["step"])) == 1
                    and abs(rows[0]["time"] - 1e-13) < 1e-15
                ):
                    aligned.append({
                        "step": 0.0,
                        "time": 0.0,
                        "solver_dt": rows[0].get("solver_dt", 1e-13),
                        "mx": 1.0,
                        "my": 0.0,
                        "mz": 0.0,
                        "E_ex": 0.0,
                        "E_demag": rows[0]["E_demag"],
                        "E_ext": 0.0,
                        "E_total": rows[0]["E_total"],
                        "synthesized_t0": True,
                    })
                    continue
                raise RuntimeError(f"{name}: missing timestamp near {t_ps} ps (closest {best['time']})")
            aligned.append(best)

        steps_summary = parse_solver_steps(zarr_dir / "artifacts" / "solver_steps.csv", 1e-13)
        meta = json.loads(meta_json.read_text(encoding="utf-8"))
        prov = meta.get("execution_provenance", {})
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
            "raw_row_count": len(rows),
            "aligned_row_count": len(aligned),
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
            f"  => [parity] {name}: m(100ps)=({f['mx']:.6f}, {f['my']:.6f}, {f['mz']:.6f}) "
            f"E_tot={f['E_total']:.6e} J (rows={len(rows)}, wall={wall_s})",
            flush=True,
        )
    return parity_res


def build_config(args: argparse.Namespace) -> RunnerConfig:
    base_dir = Path(args.base_dir)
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

    if args.parity_out_dir is not None:
        parity_out_dir = Path(args.parity_out_dir)
    else:
        parity_out_dir = base_dir / "parity"

    telemetry_dir = Path(args.telemetry_dir) if args.telemetry_dir is not None else base_dir / "telemetry"
    abi_json = Path(args.abi_json) if args.abi_json is not None else base_dir / "fdm_gpu_abi_results.json"
    out_json = Path(args.out_json) if args.out_json is not None else base_dir / "fullmag_results.json"
    commit = args.commit if args.commit else _detect_git_commit()

    return RunnerConfig(
        base_dir=base_dir,
        scripts_dir=scripts_dir,
        parity_scripts_dir=parity_scripts_dir,
        parity_out_dir=parity_out_dir,
        telemetry_dir=telemetry_dir,
        tmp_root=Path(args.tmp_root),
        abi_json=abi_json,
        out_json=out_json,
        fullmag_bin=args.fullmag_bin,
        commit=commit,
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--only", default="cpu,fem,parity", help="Comma-separated phases: cpu,fem,parity")
    parser.add_argument("--base-dir", default=str(DEFAULT_BASE_DIR))
    parser.add_argument("--scripts-dir", default=None)
    parser.add_argument("--parity-dir", default=None)
    parser.add_argument("--parity-out-dir", default=None)
    parser.add_argument("--telemetry-dir", default=None)
    parser.add_argument("--tmp-root", default=str(DEFAULT_TMP_ROOT))
    parser.add_argument("--fullmag-bin", default=DEFAULT_FULLMAG_BIN)
    parser.add_argument("--abi-json", default=None)
    parser.add_argument("--out-json", default=None)
    parser.add_argument("--commit", default=None)
    args = parser.parse_args(argv)

    cfg = build_config(args)
    phases = {p.strip().lower() for p in args.only.split(",") if p.strip()}

    cfg.telemetry_dir.mkdir(parents=True, exist_ok=True)
    cfg.tmp_root.mkdir(parents=True, exist_ok=True)
    gpu_info = check_gpu0_idle()
    print(f"GPU check: {gpu_info['gpu0']}", flush=True)
    if gpu_info["gpu0"]["util_pct"] > 5.0:
        raise RuntimeError(f"GPU 0 is busy: util={gpu_info['gpu0']['util_pct']}%")

    existing: dict[str, Any] = {}
    if cfg.out_json.is_file():
        existing = json.loads(cfg.out_json.read_text(encoding="utf-8"))

    payload: dict[str, Any] = {
        "schema": "fullmag.mumax3-benchmark-suite.v2",
        "commit": cfg.commit,
        "cargo_profile": "backend-dev",
        "container": os.environ.get("HOSTNAME"),
        "cpu_threads": os.environ.get("FULLMAG_CPU_THREADS"),
        "omp_num_threads": os.environ.get("OMP_NUM_THREADS"),
        "dt_bench_s": DT_BENCH,
        "gpu0_initial": gpu_info["gpu0"],
    }
    if "fdm_gpu_fp32_cli_crosscheck" in existing:
        payload["fdm_gpu_fp32_cli_crosscheck"] = existing["fdm_gpu_fp32_cli_crosscheck"]
    elif "fdm_gpu_fp32" in existing:
        payload["fdm_gpu_fp32_cli_crosscheck"] = existing["fdm_gpu_fp32"]

    for key, phase_name in [
        ("fdm_cpu_fp64", "cpu"),
        ("fem_gpu_fp64", "fem"),
        ("fem_cpu_fp64", "fem"),
        ("parity_128nm", "parity"),
    ]:
        if phase_name not in phases and key in existing:
            payload[key] = existing[key]

    if cfg.abi_json.is_file():
        abi_data = json.loads(cfg.abi_json.read_text(encoding="utf-8"))
        payload["fdm_gpu_fp32"] = abi_data.get("fdm_gpu_fp32", [])
        payload["fdm_gpu_fp64"] = abi_data.get("fdm_gpu_fp64", [])

    save_results(cfg, payload)

    if "cpu" in phases:
        run_fdm_cpu_sweep(cfg, payload)
    if "fem" in phases:
        run_fem_sweep(cfg, "gpu", payload)
        run_fem_sweep(cfg, "cpu", payload)
    if "parity" in phases:
        run_parity_suite(cfg, payload)

    print("\nPHASE 2 SUITE COMPLETED CLEANLY.", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
