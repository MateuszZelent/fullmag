#!/usr/bin/env python3
"""In-process benchmark of Fullmag's native FDM CUDA solver (libfullmag_fdm.so).

Measures pure GPU time-stepping throughput (single/double, Heun, exchange + 2D
thin-film zero-padded Newell FFT demag + uniform Zeeman, STATS_NONE) across
n=32..4096 inside the built Docker DEV backend container.
"""

from __future__ import annotations

import argparse
import ctypes
import gc
import json
import math
import os
import re
import statistics
import subprocess
import time
from pathlib import Path
from typing import Any


DEFAULT_HEADER = os.environ.get("FULLMAG_FDM_HEADER", "/opt/fullmag/source/native/include/fullmag_fdm.h")
DEFAULT_LIB_PATH = os.environ.get("FULLMAG_FDM_LIB", "/opt/fullmag/package/lib/libfullmag_fdm.so")
CUDART_CANDIDATES = ("libcudart.so", "/usr/local/cuda/lib64/libcudart.so")
DEFAULT_OUT_JSON = os.environ.get(
    "FULLMAG_BENCH_ABI_OUT", "/state/runs/docker-all/mumax3-bench/fdm_gpu_abi_results.json"
)

MU0 = 4.0e-7 * math.pi
DT_S = 3.4e-14
GAMMA_LL_SI = 175950000000.0 * MU0  # MuMax3 GammaLL=1.7595e11 rad/(s*T) -> mu0*GammaLL

SCALARS = {
    "double": ctypes.c_double,
    "float": ctypes.c_float,
    "int": ctypes.c_int,
    "char": ctypes.c_char,
    "uint64_t": ctypes.c_uint64,
    "uint32_t": ctypes.c_uint32,
    "int32_t": ctypes.c_int32,
    "uint8_t": ctypes.c_uint8,
}


def strip_comments(text: str) -> str:
    return re.sub(r"/\*.*?\*/", "", re.sub(r"//[^\n]*", "", text), flags=re.S)


def parse_struct(
    text: str,
    name: str,
    known: dict[str, type],
    *,
    header: Path | str = DEFAULT_HEADER,
) -> type:
    match = re.search(r"typedef struct\s*\{([^{}]*)\}\s*" + name + r"\s*;", text)
    if match is None:
        raise RuntimeError(f"struct {name} not found in {header}")
    fields = []
    for decl in match.group(1).split(";"):
        decl = " ".join(decl.split())
        if not decl:
            continue
        m = re.fullmatch(
            r"(?:const )?([A-Za-z_][\w]*)\s*(\*?)\s*([A-Za-z_]\w*)(?:\[(\d+)\])?",
            decl,
        )
        if m is None:
            raise RuntimeError(f"unparsed field in {name}: {decl!r}")
        ctype_name, pointer, field, count = m.groups()
        if pointer:
            ctype = ctypes.c_void_p
        elif ctype_name in SCALARS:
            ctype = SCALARS[ctype_name]
        elif ctype_name in known:
            ctype = known[ctype_name]
        elif re.search(r"typedef enum\s*\{[^{}]*\}\s*" + ctype_name + r"\s*;", text):
            ctype = ctypes.c_int
        else:
            raise RuntimeError(f"unknown type {ctype_name} in {name}")
        fields.append((field, ctype * int(count) if count else ctype))
    return type(name, (ctypes.Structure,), {"_fields_": fields})


def enum_value(text: str, name: str) -> int:
    match = re.search(r"\b" + name + r"\s*=\s*(\d+)", text)
    if match is None:
        raise RuntimeError(f"enum value {name} not found")
    return int(match.group(1))


def load_cudart() -> ctypes.CDLL:
    for cand in CUDART_CANDIDATES:
        try:
            lib = ctypes.CDLL(cand)
            lib.cudaDeviceSynchronize.restype = ctypes.c_int
            lib.cudaDeviceSynchronize.argtypes = []
            return lib
        except OSError:
            continue
    raise RuntimeError("Failed to load libcudart.so")


def gpu0_status() -> dict[str, Any]:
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
    for line in res.stdout.strip().splitlines():
        parts = [p.strip() for p in line.split(",")]
        if parts and int(parts[0]) == 0:
            return {
                "index": 0,
                "name": parts[1],
                "util_pct": float(parts[2]),
                "mem_used_mib": float(parts[3]),
                "mem_total_mib": float(parts[4]),
            }
    raise RuntimeError("GPU 0 not visible")


def step_count_for_size(n: int) -> int:
    if n <= 128:
        return 2000
    if n == 256:
        return 1000
    if n == 512:
        return 500
    if n == 1024:
        return 200
    return 100


def warmup_for_size(n: int) -> int:
    return 20 if n <= 512 else 4


def upsert_row(results: dict[str, Any], lane_key: str, row: dict[str, Any]) -> None:
    existing = [r for r in results.get(lane_key, []) if r.get("n") != row.get("n")]
    existing.append(row)
    existing.sort(key=lambda r: r["n"])
    results[lane_key] = existing


def run_benchmark(
    *,
    precision: str,
    sizes: list[int],
    header: Path,
    lib_path: str,
    out_json: Path,
) -> int:
    import numpy as np

    os.environ["CUDA_VISIBLE_DEVICES"] = "0"
    gpu0 = gpu0_status()
    print(f"GPU 0 status ({precision}): {gpu0}", flush=True)
    if gpu0["util_pct"] > 5.0:
        raise RuntimeError(f"GPU 0 busy: util={gpu0['util_pct']}%")

    text = strip_comments(header.read_text(encoding="utf-8"))
    known: dict[str, type] = {}
    for sname in ("fullmag_fdm_grid_desc", "fullmag_fdm_material_desc"):
        known[sname] = parse_struct(text, sname, known, header=header)
    plan_t = parse_struct(text, "fullmag_fdm_plan_desc", known, header=header)
    stats_t = parse_struct(text, "fullmag_fdm_step_stats", known, header=header)
    devinfo_t = parse_struct(text, "fullmag_fdm_device_info", known, header=header)
    pipe_t = parse_struct(text, "fullmag_fdm_local_pipeline_telemetry_v1", known, header=header)
    ws_t = parse_struct(text, "fullmag_fdm_gpu_workspace_telemetry_v1", known, header=header)
    ppol_t = parse_struct(text, "fullmag_fdm_precision_policy_telemetry_v1", known, header=header)
    epcache_t = parse_struct(text, "fullmag_fdm_endpoint_cache_telemetry_v1", known, header=header)

    assert ctypes.sizeof(pipe_t) == 208
    assert ctypes.sizeof(ws_t) == 160
    assert ctypes.sizeof(ppol_t) == 40
    assert ctypes.sizeof(epcache_t) == 240

    lib = ctypes.CDLL(lib_path)
    cudart = load_cudart()

    lib.fullmag_fdm_is_available.restype = ctypes.c_int
    lib.fullmag_fdm_is_available.argtypes = []
    lib.fullmag_fdm_backend_create.restype = ctypes.c_void_p
    lib.fullmag_fdm_backend_create.argtypes = [ctypes.POINTER(plan_t)]
    lib.fullmag_fdm_backend_last_error.restype = ctypes.c_char_p
    lib.fullmag_fdm_backend_last_error.argtypes = [ctypes.c_void_p]
    lib.fullmag_fdm_backend_destroy.restype = None
    lib.fullmag_fdm_backend_destroy.argtypes = [ctypes.c_void_p]
    lib.fullmag_fdm_backend_step.restype = ctypes.c_int
    lib.fullmag_fdm_backend_step.argtypes = [ctypes.c_void_p, ctypes.c_double, ctypes.POINTER(stats_t)]
    lib.fullmag_fdm_backend_get_device_info.restype = ctypes.c_int
    lib.fullmag_fdm_backend_get_device_info.argtypes = [ctypes.c_void_p, ctypes.POINTER(devinfo_t)]
    lib.fullmag_fdm_backend_get_local_pipeline_telemetry_v1.restype = ctypes.c_int
    lib.fullmag_fdm_backend_get_local_pipeline_telemetry_v1.argtypes = [ctypes.c_void_p, ctypes.POINTER(pipe_t)]
    lib.fullmag_fdm_backend_get_gpu_workspace_telemetry_v1.restype = ctypes.c_int
    lib.fullmag_fdm_backend_get_gpu_workspace_telemetry_v1.argtypes = [ctypes.c_void_p, ctypes.POINTER(ws_t)]
    lib.fullmag_fdm_backend_get_precision_policy_telemetry_v1.restype = ctypes.c_int
    lib.fullmag_fdm_backend_get_precision_policy_telemetry_v1.argtypes = [ctypes.c_void_p, ctypes.POINTER(ppol_t)]
    lib.fullmag_fdm_backend_get_endpoint_cache_telemetry_v1.restype = ctypes.c_int
    lib.fullmag_fdm_backend_get_endpoint_cache_telemetry_v1.argtypes = [ctypes.c_void_p, ctypes.POINTER(epcache_t)]

    if lib.fullmag_fdm_is_available() == 0:
        raise RuntimeError("fullmag_fdm_is_available() == 0")

    prec_enum = {
        "single": enum_value(text, "FULLMAG_FDM_PRECISION_SINGLE"),
        "double": enum_value(text, "FULLMAG_FDM_PRECISION_DOUBLE"),
    }
    integrator_heun = enum_value(text, "FULLMAG_FDM_INTEGRATOR_HEUN")
    stats_none = enum_value(text, "FULLMAG_FDM_STATS_NONE")
    exch_harmonic = enum_value(text, "FULLMAG_FDM_EXCHANGE_PAIR_HARMONIC_MEAN")

    if out_json.is_file():
        results = json.loads(out_json.read_text(encoding="utf-8"))
    else:
        results = {
            "schema": "fullmag.fdm_gpu_abi_benchmark.v1",
            "lib_path": lib_path,
            "header_path": str(header),
            "gpu0": gpu0,
            "dt_s": DT_S,
            "integrator": "heun",
            "stats_mode": "FULLMAG_FDM_STATS_NONE",
            "fdm_gpu_fp32": [],
            "fdm_gpu_fp64": [],
        }

    out_json.parent.mkdir(parents=True, exist_ok=True)
    lane_key = "fdm_gpu_fp32" if precision == "single" else "fdm_gpu_fp64"
    repeats = 3

    for n in sizes:
        n_cells = n * n
        n_steps = step_count_for_size(n)
        warmup_steps = warmup_for_size(n)
        px = 2 * n
        py = 2 * n
        pz = 1
        spec_len = 2 * px * py * pz

        print(
            f"\n>>> [{lane_key}] n={n} ({n_cells} cells, FFT {px}x{py}x{pz}, warmup={warmup_steps}, {n_steps} steps x {repeats})",
            flush=True,
        )
        handle = None
        m0 = None
        spec = None
        failed = False
        try:
            m0 = np.zeros((n_cells, 3), dtype=np.float64)
            m0[:, 0] = 1.0
            spec = np.empty(spec_len, dtype=np.float64)
            spec[0::2] = -1.0e-4
            spec[1::2] = 0.0

            plan = plan_t()
            plan.grid.nx = n
            plan.grid.ny = n
            plan.grid.nz = 1
            plan.grid.dx = 4.0e-9
            plan.grid.dy = 4.0e-9
            plan.grid.dz = 4.0e-9
            plan.material.saturation_magnetisation = 800_000.0
            plan.material.exchange_stiffness = 13.0e-12
            plan.material.damping = 0.01
            plan.material.gyromagnetic_ratio = GAMMA_LL_SI
            plan.precision = prec_enum[precision]
            plan.integrator = integrator_heun
            plan.disable_precession = 0
            plan.enable_exchange = 1
            plan.enable_demag = 1
            plan.has_external_field = 1
            plan.external_field_am[0] = 0.0
            plan.external_field_am[1] = 0.01 / MU0
            plan.external_field_am[2] = 0.0

            spec_ptr = spec.ctypes.data
            plan.demag_kernel_xx_spectrum = spec_ptr
            plan.demag_kernel_yy_spectrum = spec_ptr
            plan.demag_kernel_zz_spectrum = spec_ptr
            plan.demag_kernel_xy_spectrum = spec_ptr
            plan.demag_kernel_xz_spectrum = spec_ptr
            plan.demag_kernel_yz_spectrum = spec_ptr
            plan.demag_kernel_spectrum_len = spec_len
            plan.demag_fft_nx = px
            plan.demag_fft_ny = py
            plan.demag_fft_nz = pz

            plan.initial_magnetization_xyz = m0.ctypes.data
            plan.initial_magnetization_len = 3 * n_cells
            plan.stats_mode = stats_none
            plan.stats_stride = 1
            plan.exchange_pair_default = exch_harmonic

            t_create0 = time.perf_counter()
            handle = lib.fullmag_fdm_backend_create(ctypes.byref(plan))
            t_create_s = time.perf_counter() - t_create0
            if not handle:
                raise RuntimeError("create returned NULL (OOM/preflight)")
            err = lib.fullmag_fdm_backend_last_error(handle)
            if err:
                raise RuntimeError(err.decode("utf-8", errors="replace"))

            stats = stats_t()
            for _ in range(warmup_steps):
                rc = lib.fullmag_fdm_backend_step(handle, DT_S, ctypes.byref(stats))
                if rc != 0:
                    msg = (lib.fullmag_fdm_backend_last_error(handle) or b"").decode("utf-8", errors="replace")
                    raise RuntimeError(f"warmup step failed rc={rc}: {msg}")
            sync_rc = cudart.cudaDeviceSynchronize()
            if sync_rc != 0:
                raise RuntimeError(f"cudaDeviceSynchronize after warmup failed: {sync_rc}")

            rep_walls: list[float] = []
            for rep in range(repeats):
                cudart.cudaDeviceSynchronize()
                t0 = time.perf_counter()
                for _ in range(n_steps):
                    rc = lib.fullmag_fdm_backend_step(handle, DT_S, ctypes.byref(stats))
                    if rc != 0:
                        msg = (lib.fullmag_fdm_backend_last_error(handle) or b"").decode("utf-8", errors="replace")
                        raise RuntimeError(f"step failed rc={rc}: {msg}")
                sync_rc = cudart.cudaDeviceSynchronize()
                t1 = time.perf_counter()
                if sync_rc != 0:
                    raise RuntimeError(f"cudaDeviceSynchronize after rep {rep} failed: {sync_rc}")
                rep_walls.append(t1 - t0)

            pipe = pipe_t(abi_version=1, struct_size=ctypes.sizeof(pipe_t))
            ws = ws_t(abi_version=1, struct_size=ctypes.sizeof(ws_t))
            ppol = ppol_t(abi_version=1, struct_size=ctypes.sizeof(ppol_t))
            ep = epcache_t(abi_version=1, struct_size=ctypes.sizeof(epcache_t))
            dev = devinfo_t()

            lib.fullmag_fdm_backend_get_local_pipeline_telemetry_v1(handle, ctypes.byref(pipe))
            lib.fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(handle, ctypes.byref(ws))
            lib.fullmag_fdm_backend_get_precision_policy_telemetry_v1(handle, ctypes.byref(ppol))
            lib.fullmag_fdm_backend_get_endpoint_cache_telemetry_v1(handle, ctypes.byref(ep))
            lib.fullmag_fdm_backend_get_device_info(handle, ctypes.byref(dev))

            med_wall = statistics.median(rep_walls)
            min_wall = min(rep_walls)
            max_wall = max(rep_walls)
            per_step_s = med_wall / n_steps
            ms_per_step = per_step_s * 1e3
            ms_min = (min_wall / n_steps) * 1e3
            ms_max = (max_wall / n_steps) * 1e3
            throughput = (n_cells * 2.0) / per_step_s
            expected_steps = warmup_steps + repeats * n_steps

            row = {
                "n": n,
                "n_cells": n_cells,
                "fft_grid": [px, py, pz],
                "status": "ok",
                "method": "in_process_ctypes_abi_cudaDeviceSynchronize",
                "create_wall_s": t_create_s,
                "warmup_steps": warmup_steps,
                "timed_steps_per_repeat": n_steps,
                "repeats": repeats,
                "repeat_walls_s": rep_walls,
                "evals_per_step": 2,
                "ms_per_step": ms_per_step,
                "ms_per_step_min": ms_min,
                "ms_per_step_max": ms_max,
                "spread_pct": 100.0 * (max_wall - min_wall) / med_wall,
                "cells_evals_per_s": throughput,
                "m_cells_evals_per_s": throughput / 1e6,
                "telemetry": {
                    "device_name": dev.name.split(b"\x00", 1)[0].decode("utf-8", errors="replace"),
                    "cc": f"{dev.compute_capability_major}.{dev.compute_capability_minor}",
                    "observed_step_count": ws.observed_step_count,
                    "expected_step_count": expected_steps,
                    "direct_fused_field_rhs_launch_count": pipe.direct_fused_field_rhs_launch_count,
                    "executed_realization": pipe.executed_realization,
                    "precision_realization": ppol.realization,
                    "step_fft_plan_creation_count": ws.step_fft_plan_creation_count,
                    "step_device_allocation_count": ws.step_device_allocation_count,
                    "workspace_bytes": ws.workspace_bytes,
                    "peak_vram_bytes": ws.peak_vram_bytes,
                    "demag_forward_fft_count": ep.demag_forward_fft_count,
                    "demag_inverse_fft_count": ep.demag_inverse_fft_count,
                    "last_hot_loop_d2h_bytes": stats.hot_loop_d2h_bytes,
                    "last_hot_loop_host_sync_count": stats.hot_loop_host_sync_count,
                },
            }
            upsert_row(results, lane_key, row)
            print(
                f"  => [{lane_key}] n={n}: {ms_per_step:.4f} ms/step ({ms_min:.4f}..{ms_max:.4f}, spread {row['spread_pct']:.2f}%), "
                f"{throughput/1e6:.2f} M cells*evals/s, vram={ws.peak_vram_bytes/1048576:.1f} MiB, "
                f"fused_launches={pipe.direct_fused_field_rhs_launch_count}/{2*ws.observed_step_count}",
                flush=True,
            )
        except Exception as exc:
            failed = True
            row = {"n": n, "n_cells": n_cells, "status": "failed", "reason": str(exc)}
            upsert_row(results, lane_key, row)
            print(f"  FAILED [{lane_key}] n={n}: {exc}", flush=True)
        finally:
            if handle:
                lib.fullmag_fdm_backend_destroy(handle)
            del m0, spec
            gc.collect()
            out_json.write_text(json.dumps(results, indent=2), encoding="utf-8")
        if failed:
            break

    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--precision", choices=("single", "double"), required=True)
    parser.add_argument("--sizes", default="32,64,128,256,512,1024,2048,4096")
    parser.add_argument("--header", type=Path, default=Path(DEFAULT_HEADER))
    parser.add_argument("--lib", dest="lib_path", default=DEFAULT_LIB_PATH)
    parser.add_argument("--out", dest="out_json", type=Path, default=Path(DEFAULT_OUT_JSON))
    args = parser.parse_args(argv)

    sizes = [int(x.strip()) for x in args.sizes.split(",") if x.strip()]
    return run_benchmark(
        precision=args.precision,
        sizes=sizes,
        header=args.header,
        lib_path=args.lib_path,
        out_json=args.out_json,
    )


if __name__ == "__main__":
    raise SystemExit(main())
